import type { ReactNode } from "react";

/**
 * 套利页的分区容器：只负责一行口径说明与内容归属，不承载任何业务状态。
 *
 * 三区（交易 / 矩阵 / 回测）由页头下方的页签栏切换，分区里不再重复页签名称；
 * 分区是「归属」的声明，不是新的数据容器——各分区内的组件仍然读写页面原有的
 * 组合状态与后端接口，因此拆区不会改变交易、回测或图表的数据流。
 */
export function SpreadZone({
  hint,
  children,
}: {
  /** 一行口径说明：只补充当前分区特有的口径，不重复页签名称。 */
  hint: string;
  children: ReactNode;
}) {
  return (
    <section className="spread-zone" aria-label={hint}>
      <p className="spread-zone-hint" title={hint}>
        {hint}
      </p>
      <div className="spread-zone-body">{children}</div>
    </section>
  );
}