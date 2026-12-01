/** 告警偏好：声音与系统通知两个开关。 */
export interface SpreadAlertPrefs {
  sound: boolean;
  notify: boolean;
}

/**
 * 套利信号告警：声音提示 + 系统通知 + 页内横幅的发声层。
 *
 * 判定逻辑（什么时候响）在 SpreadPage 的信号effect里；本文件只负责
 * "怎么响"——与业务解耦，方便复用与静音。偏好持久化到 localStorage，
 * 通知权限向 WebView 请求一次，拒绝后 UI 不再反复打扰。
 */

/** 偏好存储键：改结构时旧配置读不出来就落到默认值，不会报错。 */
const PREFS_KEY = "rt.spread.alert.v1";

/** 模块级单例：整个页面共享一个 AudioContext，避免反复创建耗资源。 */
let audioCtx: AudioContext | null = null;

function ctx(): AudioContext | null {
  if (audioCtx) return audioCtx;
  try {
    const Ctor =
      window.AudioContext ??
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!Ctor) return null;
    audioCtx = new Ctor();
  } catch {
    audioCtx = null;
  }
  return audioCtx;
}

/** 播放一段短促的提示音：`times` 次数的 880/660Hz 交替正弦波，间隔 260ms。 */
export function playAlertBeep(times = 2): void {
  const ac = ctx();
  if (!ac) return;
  try {
    if (ac.state === "suspended") void ac.resume();
    const t0 = ac.currentTime + 0.02;
    for (let i = 0; i < times; i++) {
      const osc = ac.createOscillator();
      const gain = ac.createGain();
      const start = t0 + i * 0.26;
      osc.frequency.value = i % 2 === 0 ? 880 : 660;
      osc.type = "sine";
      gain.gain.setValueAtTime(0.0, start);
      // 快起慢落：既听得清又不爆音。
      gain.gain.linearRampToValueAtTime(0.18, start + 0.03);
      gain.gain.exponentialRampToValueAtTime(0.001, start + 0.22);
      osc.connect(gain).connect(ac.destination);
      osc.start(start);
      osc.stop(start + 0.24);
    }
  } catch {
    // 音频失败静默：告警不能因为发声层异常把信号链路打断。
  }
}

/**
 * 请求系统通知权限。返回给 UI 的提示文案：granted 为空串，
 * 其它情况给出一句可展示的原因（环境不支持/用户拒绝）。
 */
export function requestNotifyPermission(): string {
  try {
    if (typeof Notification === "undefined") return "当前环境不支持系统通知";
    if (Notification.permission === "granted") return "";
    if (Notification.permission === "denied") return "通知权限已被拒绝，请在系统设置中开启";
    void Notification.requestPermission();
    return "";
  } catch {
    return "通知权限请求失败";
  }
}

/** 发一条系统通知；权限未授予或环境不支持时静默跳过。 */
export function pushSystemNotification(title: string, body: string): void {
  try {
    if (typeof Notification === "undefined" || Notification.permission !== "granted") return;
    new Notification(title, { body, tag: "rt-spread-alert" });
  } catch {
    // 通知失败静默：同上，发声层不参与业务判定。
  }
}

/** 读取告警偏好；缺项/坏值回落默认（声音开、通知关）。 */
export function loadAlertPrefs(): SpreadAlertPrefs {
  const fallback: SpreadAlertPrefs = { sound: true, notify: false };
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw) return fallback;
    const parsed = JSON.parse(raw) as Partial<SpreadAlertPrefs>;
    return {
      sound: parsed.sound === true,
      notify: parsed.notify === true,
    };
  } catch {
    return fallback;
  }
}

/** 持久化告警偏好；存储失败静默（无痕模式等场景）。 */
export function saveAlertPrefs(prefs: SpreadAlertPrefs): void {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
  } catch {
    // 忽略写入失败。
  }
}
