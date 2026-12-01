import type { SpreadCombo } from "../../spreadBook";
import { num } from "../../format";

const MODE_TEXT: Record<SpreadCombo["mode"], string> = {
  diff: "1:1",
  ols: "OLS",
  fixed: "固定价差",
};

export interface ComboListProps {
  combos: SpreadCombo[];
  activeId: string | null;
  /** 每个组合的实时价差文案，未收到行情时为空。 */
  liveSpread: Record<string, string | null>;
  onSelect: (id: string) => void;
  onCreate: () => void;
  onDuplicate: () => void;
  onDelete: () => void;
}

/** 左侧套利组合列表：选择、新建、复制、删除。 */
export function ComboList({
  combos,
  activeId,
  liveSpread,
  onSelect,
  onCreate,
  onDuplicate,
  onDelete,
}: ComboListProps) {
  return (
    <div className="grid combo-box">
      {combos.length === 0 ? (
        <p className="muted small">还没有套利组合，点击下方「新建」开始。</p>
      ) : (
        <div className="combo-list">
          {combos.map((c) => (
            <button
              key={c.id}
              className={c.id === activeId ? "active" : ""}
              onClick={() => onSelect(c.id)}
            >
              {/* 名字由两腿派生（spreadBook.comboName），与监控矩阵同一口径。 */}
              <span className="mono">{c.name}</span>
              <span className="muted small">
                {MODE_TEXT[c.mode]} · 价差 {liveSpread[c.id] ?? "-"}
              </span>
            </button>
          ))}
        </div>
      )}
      <div className="row gap combo-actions">
        <button className="ghost" onClick={onCreate}>
          新建
        </button>
        <button className="ghost" onClick={onDuplicate} disabled={!activeId}>
          复制
        </button>
        <button className="ghost" onClick={onDelete} disabled={!activeId}>
          删除
        </button>
      </div>
      {activeId && (
        <p className="muted small">
          当前组合：{combos.find((c) => c.id === activeId)?.name ?? "-"} ·{" "}
          {num(combos.find((c) => c.id === activeId)?.window ?? null, 0)} 根窗口
        </p>
      )}
    </div>
  );
}
