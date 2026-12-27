use windows::Win32::System::ProcessStatus::{
    K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::Threading::GetCurrentProcess;

/// Returns the current process working set memory usage in megabytes (MB).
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

/// Hints Windows to trim unused working set pages for this process (e.g. when minimized).
pub fn trim_working_set() -> bool {
    unsafe { K32EmptyWorkingSet(GetCurrentProcess()).as_bool() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_set_mb_reports_positive_memory() {
        let mb = current_working_set_mb();
        assert!(mb > 1.0, "expected positive process working set, got {}", mb);
    }
}
