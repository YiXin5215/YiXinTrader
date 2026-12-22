//! 命令行入口：无 UI 也能完成「数据 → 回测 → 优化 → 策略管理 → 回放」全链路。
//!
//! 子命令实现位于共享 crate `yixin-cli`；本文件只保留二进制名、简介与 `--root` 装配。

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use yixin_cli::{Ctx, Product, SharedCommand};

#[derive(Debug, Parser)]
#[command(
    name = "yixin-trader",
    version,
    about = "YiXinTrader · Rust 期货量化工具（数据/回测/优化/策略/回放）"
)]
struct Cli {
    /// 工作区根目录（含 config/data/strategies）。
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Command {
    #[command(flatten)]
    Shared(SharedCommand),
}

fn main() -> Result<()> {
    yixin_cli::init_tracing();
    let cli = Cli::parse();
    let ctx = Ctx::new(cli.root, Product::Trader)?;
    match cli.command {
        Command::Shared(cmd) => yixin_cli::run(&ctx, cmd),
    }
}
