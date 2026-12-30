//! Zero-dependency native Windows CPU & physical memory resource sampler.
//!
//! Calls `kernel32.dll` `GetSystemTimes` and `GlobalMemoryStatusEx` directly via lightweight
//! Win32 FFI (no polling threads, no WMI, no extra crate dependencies).

/// Snapshot of host CPU and physical memory utilization.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SystemMetrics {
    pub cpu_percent: f32,
    pub mem_percent: f32,
    pub mem_used_gb: f32,
    pub mem_total_gb: f32,
}

impl SystemMetrics {
    /// Concise rounded CPU percentage label (e.g. `"18%"`).
    pub fn cpu_label(&self) -> String {
        let pct = sanitize_percent(self.cpu_percent).round() as u32;
        format!("{pct}%")
    }

    /// Concise rounded memory percentage label (e.g. `"46%"`).
    pub fn mem_label(&self) -> String {
        let pct = sanitize_percent(self.mem_percent).round() as u32;
        format!("{pct}%")
    }

    /// Concise Simplified Chinese physical memory detail (e.g. `"内存 14.7 / 32.0 GB"`).
    pub fn mem_detail_tooltip(&self) -> String {
        let total = if self.mem_total_gb.is_finite() {
            self.mem_total_gb.max(0.0)
        } else {
            0.0
        };
        let used = if self.mem_used_gb.is_finite() {
            self.mem_used_gb.clamp(0.0, total)
        } else {
            0.0
        };
        format!("内存 {used:.1} / {total:.1} GB")
    }
}

/// Stateful host CPU & memory sampler tracking previous `(idle, kernel, user)` `FILETIME` counts.
#[derive(Debug, Clone)]
pub struct SystemMetricsSampler {
    prev_cpu: Option<(u64, u64, u64)>,
    last_cpu_percent: f32,
}

impl Default for SystemMetricsSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemMetricsSampler {
    /// Create a new sampler and immediately capture an initial CPU baseline so the next
    /// [`Self::sample`] call computes a real CPU utilization delta.
    pub fn new() -> Self {
        Self {
            prev_cpu: read_system_times(),
            last_cpu_percent: 0.0,
        }
    }

    /// Sample current host CPU utilization delta and physical memory usage.
    pub fn sample(&mut self) -> SystemMetrics {
        if let Some(curr) = read_system_times() {
            if let Some(prev) = self.prev_cpu {
                if curr != prev {
                    self.last_cpu_percent = compute_cpu_percent(prev, curr);
                    self.prev_cpu = Some(curr);
                }
            } else {
                self.prev_cpu = Some(curr);
            }
        }

        let (mem_percent, mem_used_gb, mem_total_gb) = read_memory_status().unwrap_or((0.0, 0.0, 0.0));
        SystemMetrics {
            cpu_percent: sanitize_percent(self.last_cpu_percent),
            mem_percent: sanitize_percent(mem_percent),
            mem_used_gb,
            mem_total_gb,
        }
    }
}

/// Compute host CPU usage percentage (`0.0..=100.0`) from two `(idle, kernel, user)` `FILETIME`
/// samples returned by Win32 `GetSystemTimes` (where `kernel` already includes `idle`).
///
/// Handles zero deltas, counter regressions, and idle-exceeds-total skew safely without `NaN`.
pub fn compute_cpu_percent(prev: (u64, u64, u64), curr: (u64, u64, u64)) -> f32 {
    let idle_delta = curr.0.saturating_sub(prev.0);
    let kernel_delta = curr.1.saturating_sub(prev.1);
    let user_delta = curr.2.saturating_sub(prev.2);
    let total_delta = kernel_delta.saturating_add(user_delta);
    if total_delta == 0 {
        return 0.0;
    }
    let busy_delta = total_delta.saturating_sub(idle_delta);
    let pct = (busy_delta as f64 / total_delta as f64) * 100.0;
    if pct.is_finite() {
        pct.clamp(0.0, 100.0) as f32
    } else {
        0.0
    }
}

#[inline]
fn sanitize_percent(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

#[cfg(windows)]
mod platform {
    use std::mem::size_of;

    const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    impl Default for MemoryStatusEx {
        fn default() -> Self {
            Self {
                dw_length: size_of::<Self>() as u32,
                dw_memory_load: 0,
                ull_total_phys: 0,
                ull_avail_phys: 0,
                ull_total_page_file: 0,
                ull_avail_page_file: 0,
                ull_total_virtual: 0,
                ull_avail_virtual: 0,
                ull_avail_extended_virtual: 0,
            }
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimes(
            lp_idle_time: *mut FileTime,
            lp_kernel_time: *mut FileTime,
            lp_user_time: *mut FileTime,
        ) -> i32;
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }

    #[inline]
    fn filetime_to_u64(ft: FileTime) -> u64 {
        (u64::from(ft.dw_high_date_time) << 32) | u64::from(ft.dw_low_date_time)
    }

    pub(super) fn read_system_times() -> Option<(u64, u64, u64)> {
        let mut idle = FileTime::default();
        let mut kernel = FileTime::default();
        let mut user = FileTime::default();
        // SAFETY: All three pointers point to valid, initialized stack `FileTime` structs.
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        if ok != 0 {
            Some((
                filetime_to_u64(idle),
                filetime_to_u64(kernel),
                filetime_to_u64(user),
            ))
        } else {
            None
        }
    }

    pub(super) fn read_memory_status() -> Option<(f32, f32, f32)> {
        let mut status = MemoryStatusEx::default();
        // SAFETY: `status` is valid, properly aligned, and has `dw_length == sizeof(MEMORYSTATUSEX)`.
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        if ok == 0 || status.ull_total_phys == 0 {
            return None;
        }
        let total_bytes = status.ull_total_phys;
        let avail_bytes = status.ull_avail_phys.min(total_bytes);
        let used_bytes = total_bytes.saturating_sub(avail_bytes);
        let total_gb = (total_bytes as f64 / BYTES_PER_GIB) as f32;
        let used_gb = (used_bytes as f64 / BYTES_PER_GIB) as f32;
        let percent = ((used_bytes as f64 / total_bytes as f64) * 100.0).clamp(0.0, 100.0) as f32;
        Some((percent, used_gb, total_gb))
    }
}

#[cfg(not(windows))]
mod platform {
    pub(super) fn read_system_times() -> Option<(u64, u64, u64)> {
        None
    }

    pub(super) fn read_memory_status() -> Option<(f32, f32, f32)> {
        None
    }
}

use platform::{read_memory_status, read_system_times};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_cpu_percent_calculates_exact_deltas_and_guards_edge_cases() {
        // 750 idle out of (800 kernel + 200 user) = 1000 total => 25% busy
        let pct = compute_cpu_percent((1000, 2000, 500), (1750, 2800, 700));
        assert!((pct - 25.0).abs() < 0.01, "expected 25%, got {pct}");

        // 100% busy (idle unchanged while kernel+user advance)
        let full = compute_cpu_percent((500, 500, 500), (500, 900, 600));
        assert!((full - 100.0).abs() < 0.01, "expected 100%, got {full}");

        // 0% busy (all kernel delta is idle, zero user delta)
        let idle = compute_cpu_percent((100, 100, 100), (600, 600, 100));
        assert!((idle - 0.0).abs() < 0.01, "expected 0%, got {idle}");

        // Zero delta -> 0.0 without NaN
        let zero = compute_cpu_percent((1234, 5678, 910), (1234, 5678, 910));
        assert_eq!(zero, 0.0);
        assert!(zero.is_finite());

        // Counter wrap / regression -> 0.0 safely
        let regressed = compute_cpu_percent((5000, 8000, 2000), (1000, 2000, 500));
        assert_eq!(regressed, 0.0);

        // Idle delta slightly exceeding total delta -> clamped cleanly to 0.0
        let skewed = compute_cpu_percent((100, 100, 100), (700, 500, 100));
        assert_eq!(skewed, 0.0);
    }

    #[test]
    fn system_metrics_labels_and_chinese_tooltip_formatting() {
        let m = SystemMetrics {
            cpu_percent: 18.4,
            mem_percent: 45.6,
            mem_used_gb: 14.72,
            mem_total_gb: 32.0,
        };
        assert_eq!(m.cpu_label(), "18%");
        assert_eq!(m.mem_label(), "46%");
        assert_eq!(m.mem_detail_tooltip(), "内存 14.7 / 32.0 GB");

        let weird = SystemMetrics {
            cpu_percent: f32::NAN,
            mem_percent: 142.0,
            mem_used_gb: 99.0,
            mem_total_gb: 16.0,
        };
        assert_eq!(weird.cpu_label(), "0%");
        assert_eq!(weird.mem_label(), "100%");
        assert_eq!(weird.mem_detail_tooltip(), "内存 16.0 / 16.0 GB");
    }

    #[cfg(windows)]
    #[test]
    fn memory_status_struct_matches_exact_win32_abi_size() {
        assert_eq!(std::mem::size_of::<platform::MemoryStatusEx>(), 64);
    }

    #[cfg(windows)]
    #[test]
    fn live_windows_sampler_reads_real_memory_and_clamped_cpu() {
        let mut sampler = SystemMetricsSampler::new();
        std::thread::sleep(std::time::Duration::from_millis(45));
        let metrics = sampler.sample();

        assert!(
            metrics.mem_total_gb > 0.0 && metrics.mem_total_gb.is_finite(),
            "expected positive total RAM, got {:?}",
            metrics
        );
        assert!(
            metrics.mem_used_gb > 0.0 && metrics.mem_used_gb <= metrics.mem_total_gb + 0.1,
            "expected 0 < used <= total, got {:?}",
            metrics
        );
        assert!(
            metrics.cpu_percent.is_finite() && (0.0..=100.0).contains(&metrics.cpu_percent),
            "expected finite clamped cpu_percent, got {:?}",
            metrics
        );
        assert!(
            metrics.mem_percent.is_finite() && (0.0..=100.0).contains(&metrics.mem_percent),
            "expected finite clamped mem_percent, got {:?}",
            metrics
        );
        assert!(metrics.cpu_label().ends_with('%'));
        assert!(metrics.mem_label().ends_with('%'));
        assert!(metrics.mem_detail_tooltip().starts_with("内存 "));
        assert!(metrics.mem_detail_tooltip().ends_with(" GB"));
    }
}
