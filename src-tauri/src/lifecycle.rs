//! 运行生命周期记录：启动、正常退出，以及上次是否异常退出。
//!
//! 报备要求「启动、连接、断开、重连、异常退出等运行事件及时间」可查。
//! 连接类事件在合规日志里；这里落 `logs/lifecycle/<YYYYMMDD>.jsonl`：
//! - 每次启动写 `startup`；
//! - 窗口关闭/正常退出写 `normal_exit`，并删除运行标记；
//! - 启动时若发现运行标记残留，补一条 `abnormal_exit`（进程被杀/崩溃）。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Local;
use yixin_trader_app::AppPaths;

static EXIT_RECORDED: AtomicBool = AtomicBool::new(false);

fn marker(paths: &AppPaths) -> std::path::PathBuf {
    paths.logs_dir().join(".running")
}

/// 追加一行生命周期事件；写盘失败只告警，不能影响交易主流程。
fn append(paths: &AppPaths, event: &str, detail: &str) {
    let now = Local::now().naive_local();
    let dir = paths.logs_dir().join("lifecycle");
    if let Err(e) = fs::create_dir_all(&dir) {
        tracing::warn!(error = %e, "创建生命周期日志目录失败");
        return;
    }
    let path = dir.join(format!("{}.jsonl", now.format("%Y%m%d")));
    let detail = detail.replace('"', "'");
    let line = format!(
        "{{\"ts\":\"{}\",\"event\":\"{}\",\"detail\":\"{}\"}}\n",
        now.format("%Y-%m-%d %H:%M:%S%.3f"),
        event,
        detail
    );
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut file) => {
            if let Err(e) = file.write_all(line.as_bytes()) {
                tracing::warn!(error = %e, "生命周期事件落盘失败");
            }
        }
        Err(e) => tracing::warn!(error = %e, "打开生命周期日志失败"),
    }
}

/// 启动时调用：补记上次异常退出（若有），写本次启动并留运行标记。
pub fn on_startup(paths: &AppPaths) {
    let marker = marker(paths);
    if let Ok(previous) = fs::read_to_string(&marker) {
        append(
            paths,
            "abnormal_exit",
            &format!("上次运行未正常退出（运行标记起始 {}）", previous.trim()),
        );
    }
    append(paths, "startup", "YiXinTrader 启动");
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(e) = fs::write(
        &marker,
        Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    ) {
        tracing::warn!(error = %e, "写运行标记失败");
    }
}

/// 正常退出时调用：写 `normal_exit` 并删除运行标记；重复调用只记一次。
pub fn on_exit(paths: &AppPaths) {
    if EXIT_RECORDED.swap(true, Ordering::SeqCst) {
        return;
    }
    append(paths, "normal_exit", "正常退出");
    if let Err(e) = fs::remove_file(marker(paths)) {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %e, "删除运行标记失败");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(dir: &std::path::Path) -> AppPaths {
        AppPaths::new(dir)
    }

    fn events(paths: &AppPaths) -> Vec<String> {
        let dir = paths.logs_dir().join("lifecycle");
        let mut out = Vec::new();
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Ok(text) = fs::read_to_string(entry.path()) {
                    out.extend(text.lines().map(str::to_string));
                }
            }
        }
        out
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "yixin-lifecycle-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn startup_and_normal_exit_are_recorded() {
        let dir = scratch("normal");
        let paths = paths(&dir);
        on_startup(&paths);
        on_exit(&paths);
        let log = events(&paths).join("\n");
        assert!(log.contains("\"event\":\"startup\""), "{log}");
        assert!(log.contains("\"event\":\"normal_exit\""), "{log}");
        assert!(!marker(&paths).exists(), "正常退出应删除运行标记");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leftover_marker_records_abnormal_exit() {
        let dir = scratch("abnormal");
        let paths = paths(&dir);
        fs::create_dir_all(paths.logs_dir()).unwrap();
        fs::write(marker(&paths), "2026-12-14 09:00:00").unwrap();
        on_startup(&paths);
        let log = events(&paths).join("\n");
        assert!(log.contains("\"event\":\"abnormal_exit\""), "{log}");
        assert!(log.contains("2026-12-14 09:00:00"), "{log}");
        let _ = fs::remove_dir_all(&dir);
    }
}
