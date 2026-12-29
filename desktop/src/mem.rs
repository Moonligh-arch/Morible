#[cfg(target_os = "windows")]
use windows::Win32::System::ProcessStatus::{
    K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
#[cfg(target_os = "windows")]
use windows::Win32::System::Threading::GetCurrentProcess;

/// Parses `VmRSS:` in kilobytes from `/proc/self/status` content and returns megabytes (MB).
#[cfg(any(target_os = "linux", test))]
pub fn parse_proc_status_vmrss_mb(content: &str) -> Option<f64> {
    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("VmRSS:") {
            let kb_str = trimmed.split_whitespace().nth(1)?;
            let kb: f64 = kb_str.parse().ok()?;
            return Some(kb / 1024.0);
        }
    }
    None
}

/// Returns the current process working set memory usage in megabytes (MB).
#[cfg(target_os = "windows")]
pub fn current_working_set_mb() -> f64 {
    unsafe {
        let mut pmc = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        if K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .as_bool()
        {
            pmc.WorkingSetSize as f64 / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

/// Returns the current process resident set size (`VmRSS`) in megabytes (MB) on Linux.
#[cfg(target_os = "linux")]
pub fn current_working_set_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| parse_proc_status_vmrss_mb(&s))
        .unwrap_or(0.0)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn current_working_set_mb() -> f64 {
    0.0
}

/// Hints Windows to trim unused working set pages for this process (e.g. when minimized).
#[cfg(target_os = "windows")]
pub fn trim_working_set() -> bool {
    unsafe { K32EmptyWorkingSet(GetCurrentProcess()).as_bool() }
}

/// Safe no-op on Linux (compatible across both glibc and musl/Alpine).
#[cfg(target_os = "linux")]
pub fn trim_working_set() -> bool {
    false
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn trim_working_set() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_set_mb_reports_positive_memory() {
        let mb = current_working_set_mb();
        assert!(mb > 1.0, "expected positive process working set, got {}", mb);
    }

    #[test]
    fn parse_proc_status_vmrss_mb_parses_linux_status() {
        let sample = "Name:\tmorible-desktop\nState:\tS (sleeping)\nVmPeak:\t  204800 kB\nVmRSS:\t   96051 kB\nThreads:\t6\n";
        let mb = parse_proc_status_vmrss_mb(sample).expect("VmRSS parsed");
        assert!((mb - (96051.0 / 1024.0)).abs() < 1e-6);

        let missing = "Name:\tmorible-desktop\nThreads:\t4\n";
        assert!(parse_proc_status_vmrss_mb(missing).is_none());
    }
}
