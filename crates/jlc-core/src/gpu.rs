//! GPU core clock offset through the vendor `KaronOC.dll` (NVIDIA P-states).
//!
//! The DLL is not bundled with this repository. Place `KaronOC.dll` next to the
//! executable (or point `KARONOC_DLL` at it) to enable this control. When it is
//! absent, the rest of the application keeps working and the offset stays at
//! its default value.

use std::path::PathBuf;

/// Errors raised while loading or invoking `KaronOC.dll`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GpuClockError {
    #[error("未找到 KaronOC.dll（请将其放在程序目录，或设置 KARONOC_DLL 环境变量）")]
    LibraryMissing,
    #[error("加载 KaronOC.dll 失败：{0}")]
    Load(String),
    #[error("KaronOC.dll 缺少导出函数：{0}")]
    MissingSymbol(String),
    #[error("显卡核心时钟设置失败（错误码 {0}）")]
    Rejected(i32),
}

type ChangeFn = unsafe extern "C" fn(i32, i32) -> i32;
type GetFn = unsafe extern "C" fn(*mut i32, *mut i32) -> i32;

/// Loaded `KaronOC.dll` and its two P-states entry points.
pub struct GpuClock {
    _library: libloading::Library,
    change: ChangeFn,
    get: GetFn,
}

impl std::fmt::Debug for GpuClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuClock").finish_non_exhaustive()
    }
}

impl GpuClock {
    /// Searches `KARONOC_DLL`, the executable directory and the current
    /// directory for `KaronOC.dll`.
    pub fn load() -> Result<Self, GpuClockError> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(path) = std::env::var("KARONOC_DLL") {
            let path = path.trim();
            if !path.is_empty() {
                candidates.push(PathBuf::from(path));
            }
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            candidates.push(dir.join("KaronOC.dll"));
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("KaronOC.dll"));
        }

        let mut last_error = None;
        for candidate in &candidates {
            if candidate.is_absolute() && !candidate.exists() {
                continue;
            }
            // SAFETY: loading a DLL executes its initializer; the path is a
            // local file supplied by the user of this machine.
            let library = match unsafe { libloading::Library::new(candidate) } {
                Ok(library) => library,
                Err(err) => {
                    last_error = Some(err.to_string());
                    continue;
                }
            };
            // SAFETY: the symbol signatures mirror KaronOC.dll's C exports.
            let change = unsafe {
                library
                    .get::<ChangeFn>(b"ChangePstatesLevel0Settings\0")
                    .map(|symbol| *symbol)
            };
            let get = unsafe {
                library
                    .get::<GetFn>(b"GetPstatesLevel0Settings\0")
                    .map(|symbol| *symbol)
            };
            let change = match change {
                Ok(symbol) => symbol,
                Err(err) => {
                    return Err(GpuClockError::MissingSymbol(format!(
                        "ChangePstatesLevel0Settings ({err})"
                    )));
                }
            };
            let get = match get {
                Ok(symbol) => symbol,
                Err(err) => {
                    return Err(GpuClockError::MissingSymbol(format!(
                        "GetPstatesLevel0Settings ({err})"
                    )));
                }
            };
            return Ok(Self {
                _library: library,
                change,
                get,
            });
        }

        match last_error {
            Some(err) => Err(GpuClockError::Load(err)),
            None => Err(GpuClockError::LibraryMissing),
        }
    }

    /// Applies the core clock offset (0–200; 100 is the stock value). Retries
    /// up to three times like the original control center.
    pub fn apply_core_offset(&self, offset: u16) -> Result<(), GpuClockError> {
        let desired = i32::from(offset);
        let mut last_error = 0;
        for _ in 0..3 {
            let mut gr = 0i32;
            let mut mem = 0i32;
            // SAFETY: pointers are valid stack addresses for the duration of
            // the call and the signatures match the vendor DLL.
            let read_rc = unsafe { (self.get)(&mut gr, &mut mem) };
            if read_rc != 0 {
                last_error = read_rc;
                continue;
            }
            // SAFETY: same ABI as above; `mem` was filled by the vendor DLL.
            let write_rc = unsafe { (self.change)(desired, mem) };
            if write_rc == 0 {
                return Ok(());
            }
            last_error = write_rc;
        }
        Err(GpuClockError::Rejected(last_error))
    }

    /// Restores the stock core clock (100).
    pub fn reset(&self) -> Result<(), GpuClockError> {
        self.apply_core_offset(100)
    }
}
