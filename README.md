# Emergence

去中心化经济世界的模拟与观察工具。居民只看得到眼前的物品，只从自己的生活后果中学习；观察者可以从任意一次消费，一直追到改变这次选择的经历。

当前实现第一个实验 **E01｜间接交换**：一个自己不消费某件物品的居民，能否学会先接受它，再换到想要的东西？没有交易奖励、货币标签或自动撮合。

![桌面工作台：关系图、决策检查器、时间线与分支对比](docs/images/workbench.png)

## 结果

30 个独立训练种子，冻结策略、关闭探索后评估每人每轮消费率：

| 条件 | 消费率 |
|---|---:|
| 学习后 | 0.219 |
| 关闭长期折扣（γ=0） | 0.174 |
| 关闭资格迹（λ=0） | 0.161 |
| 随机基线 | 0.068 |
| 短视基线 | 0.000（停摆） |

学习与随机基线的配对差值为 +0.151，95% 区间 [+0.144, +0.158]。这说明间接交换可以习得，不说明形成了货币。解读与局限见[交付记录](docs/m0-m3-record.md)。

## 快速开始

需要 [rustup](https://rustup.rs)，工具链版本由 `rust-toolchain.toml` 固定。命令行不需要显卡或图形环境。

```sh
cargo build --release --locked -p emergence-cli
target/release/emergence-cli fixture              # 手工轨迹与资格迹数值
target/release/emergence-cli batch --ablations    # 5 个调试种子与单因素消融
target/release/emergence-cli run --eval-rounds 2000
target/release/emergence-cli verify runs/<运行编号>   # 逐轮重演比对
target/release/emergence-cli trace runs/<运行编号> --min-relays 2
```

`batch --report` 使用锁定的 30 个报告种子。实验参数在 [`config/e01.toml`](config/e01.toml)。

### 桌面端

```sh
cargo run --release --locked -p emergence-viewer -- --fixture
```

需要可用的 Vulkan、Metal 或 D3D12 驱动。Ubuntu / Debian 编译前安装：

```sh
sudo apt install libasound2-dev libudev-dev libwayland-dev libxkbcommon-dev
```

WSL 的驱动设置见[交付记录](docs/m0-m3-record.md#wsl-上用显卡运行桌面端)。

| 操作 | 作用 |
|---|---|
| 空格 / S | 暂停或继续 / 单步 |
| ← → | 在历史中逐轮移动 |
| 点击居民或时间线 | 查看该次决策；点击消费会展开取得链 |
| 拖动、滚轮、双击空白 | 平移、缩放、复位 |

## 结构

| 包 | 职责 |
|---|---|
| `crates/core` | 世界规则、结算、事件与策略接口 |
| `crates/learning` | 基于 Burn 的批量独立 SARSA(λ) 与基线 |
| `crates/runtime` | 调度、日志、检查点、重演、分支与批量评估 |
| `apps/cli` | 无界面实验工具 |
| `apps/viewer` | Bevy + egui 桌面工作台 |

两个应用共用同一个推进函数，经济规则只有一份。学习默认在 CPU 上进行；可选功能 `learn-cuda`、`learn-wgpu` 启用 GPU 后端，居民达到千人规模时才更快。

## 开发

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

完整设计见 [Emergence-Design-v0.1.md](Emergence-Design-v0.1.md)。分工、长期合作、空间市场与组织（E02～E05）尚未实现。

内置字体为思源黑体，按 [SIL OFL 1.1](apps/viewer/assets/fonts/LICENSE.txt) 分发。
