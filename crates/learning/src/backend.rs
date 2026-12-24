use burn::tensor::Device;
use emergence_core::PolicyError;
use serde::{Deserialize, Serialize};

pub const BURN_VERSION: &str = "0.22.1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    NdArray,
    Cuda,
    Wgpu,
}

impl BackendKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::NdArray => "ndarray",
            Self::Cuda => "cuda",
            Self::Wgpu => "wgpu",
        }
    }

    /// 未编译的后端明确报错，从不回退到 CPU。
    pub(crate) fn device(self) -> Result<Device, PolicyError> {
        match self {
            // 设计锁定 NdArray；Burn 0.22 已建议迁移到 flex，迁移须另做数值对照
            #[allow(deprecated)]
            Self::NdArray => Ok(Device::ndarray()),
            #[cfg(feature = "learn-cuda")]
            Self::Cuda => open(|| Device::cuda(0usize)),
            #[cfg(feature = "learn-wgpu")]
            Self::Wgpu => open(|| Device::wgpu(burn::tensor::DeviceKind::DefaultDevice)),
            #[allow(unreachable_patterns)]
            other => Err(PolicyError::Backend(format!(
                "{0} 未编译进本程序，请用 --features learn-{0} 重新构建",
                other.name()
            ))),
        }
    }
}

/// GPU 运行时在设备不可用时会 panic，这里转成可报告的错误。
#[cfg(any(feature = "learn-cuda", feature = "learn-wgpu"))]
fn open(make: fn() -> Device) -> Result<Device, PolicyError> {
    std::panic::catch_unwind(|| {
        let device = make();
        let probe = burn::tensor::Tensor::<1>::zeros([1], &device);
        probe.try_into_data().map(|_| device).map_err(|e| format!("{e:?}"))
    })
    .unwrap_or_else(|_| Err("设备初始化失败".into()))
    .map_err(PolicyError::Backend)
}
