# M0～M3 交付记录

2026-12-25 · 工具链 1.100.1 · 源码摘要 `3a142e9646a2caf2` · i7-13700K / RTX 4090 / WSL2

## 执行方式

```sh
cargo test --locked --workspace
cargo build --release --locked -p emergence-cli
target/release/emergence-cli fixture                       # 3.2 / 4.2 节手工轨迹
target/release/emergence-cli batch --report --ablations    # 30 个报告种子，约 10 秒
target/release/emergence-cli run --eval-rounds 2000        # 完整日志 + 冻结评估分支
target/release/emergence-cli verify runs/<运行编号>
target/release/emergence-cli trace runs/<运行编号> --min-relays 2
target/release/emergence-cli bench
cargo run --release --locked -p emergence-viewer           # 加 --fixture 播放手工轨迹
```

配置为 `config/e01.toml`（附录 A 原值）；正向对照为 `config/e01_direct.toml`。

### WSL 上用显卡运行桌面端

Bevy 0.20 的窗口渲染需要 Vulkan（GLES 后端拿不到窗口表面）。WSL 下安装 `vulkan-dzn`，并放行这个非一致性驱动：

```sh
sudo pacman -S vulkan-dzn
WGPU_ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER=1 WGPU_ADAPTER_NAME=4090 \
  gpuctl run --vram 2G -- cargo run --release --locked -p emergence-viewer
```

### CUDA 学习后端

将配置中的 `backend` 改为 `"cuda"`。本机需绕过 `/usr/local` 的旧 LLVM 与 cudarc 尚不认识的 CUDA 13.5：

```sh
export LLVM_SYS_231_PREFIX=/usr CUDARC_CUDA_VERSION=13040
cargo build --release --locked -p emergence-cli --features learn-cuda
```

`Cargo.lock` 把 `llvm-sys` 锁在 231.0.5，因为 231.0.6 与 `pliron-llvm 0.19.0` 不能一起编译。

## 实验结果

30 个训练种子，每个 5 条评估序列 × 2000 轮，冻结且 ε=0，标准开局。

| 条件 | 每人每轮消费率 | 与主配置的配对差值（95% bootstrap） |
|---|---:|---|
| 学习后 | 0.2190 | — |
| 随机基线 | 0.0679 | +0.1511 [+0.1443, +0.1578] |
| 短视基线 | 0.0000（150/150 停摆） | +0.2190 [+0.2123, +0.2256] |
| λ=0 | 0.1606 | +0.0584 [+0.0512, +0.0658] |
| γ=0 | 0.1738 | +0.0452 [+0.0385, +0.0518] |
| 探索率减半 / 加倍 | 0.2167 / 0.2104 | 两个区间都跨零，证据不足 |
| 品类编号置换 | 0.2190 | 每个种子恰为零 |

- γ=0 仍有 0.174：只学会“见到目标品就同意”，加上平局时随机接受，就解释了对随机基线约七成的提升。能归给长期价值的是其余约 0.045。
- 各组消费率几乎相等是记账恒等式，不是协调的证据。
- 直接互补场景（5 个调试种子）：学习 0.527，随机 0.137，短视 0.545。学习没有超过短视。
- 可重复案例：种子 0 训练 20,000 轮后冻结，A10 在第 20005～20007 轮以 G3→G2→G1→G0 换到目标品，三次均为非探索的贪心选择。

## 性能

release，E01，12 人：无日志约 3.8 万轮/秒，完整日志约 2.1 万轮/秒、每轮约 4.7 KB，暂停确认中位 66 µs。

每次学习更新的耗时（含设备同步，已剔除预热）。M4 优化了 CPU 路径，最新数据见 [M4 记录](m4-record.md#工程)：

| 居民 | NdArray CPU | CUDA 4090 |
|---:|---:|---:|
| 12 | 32 µs | 419 µs |
| 1,200 | 1,068 µs | 584 µs |
| 12,000 | 11,208 µs | 1,860 µs |

固定动作对照中 Q、Z 逐位一致；自由运行 1,000 轮的事件文件逐字节一致。

## 与设计稿的差异

- Burn 0.22 的 `Tensor` 没有后端泛型，`BurnSarsa<B>` 改为持有运行时设备，后端仍只在 learning 内可见。
- `BatchPolicy` 的方法返回 `Result`，`learn` 多一个记录级别参数，并增加 `snapshot`。

## 未解决

- Burn 0.22 已弃用 ndarray 后端，建议改用 flex。升级前需做数值对照。
- `learn-wgpu` 能编译，尚未运行对照测试。
- dzn 自称仅供测试；Bevy 默认特性档位在其上会丢失设备，程序已改用 WebGPU 档位。
- 桌面端只在 Xvfb 离屏窗口中验证过，未在 WSLg 实际窗口、Windows 与 macOS 上测试。截图为人工核对，没有自动图像比对。
- 1 万合成节点的绘制压力未测。M4、M5 未开始。
