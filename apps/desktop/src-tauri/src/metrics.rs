use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sonora_audio::AudioEngine;
use sonora_shared::{total_net_rx_bytes, CacheStats, PerfMetrics};
use sonora_store::CacheManager;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Queries Windows Private Working Set (matching Task Manager's Memory column)
/// so shared WebView2 DLL pages are not counted once per child process.
#[cfg(target_os = "windows")]
fn query_private_working_set_bytes(pid: u32) -> Option<u64> {
    use std::ffi::c_void;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_VM_READ: u32 = 0x0010;

    #[repr(C)]
    struct ProcessMemoryCountersEx2 {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
        private_working_set_size: usize,
        shared_commit_usage: u64,
    }

    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            ppsmem_counters: *mut c_void,
            cb: u32,
        ) -> i32;
    }

    unsafe {
        let mut handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
        if handle.is_null() {
            handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        }
        if handle.is_null() {
            return None;
        }
        let mut counters: ProcessMemoryCountersEx2 = std::mem::zeroed();
        counters.cb = std::mem::size_of::<ProcessMemoryCountersEx2>() as u32;
        let ok = K32GetProcessMemoryInfo(
            handle,
            (&mut counters as *mut ProcessMemoryCountersEx2).cast(),
            counters.cb,
        );
        let _ = CloseHandle(handle);
        if ok != 0 && counters.private_working_set_size > 0 {
            Some(counters.private_working_set_size as u64)
        } else {
            None
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn query_private_working_set_bytes(_pid: u32) -> Option<u64> {
    None
}

/// Asks Windows to move unused resident pages of an idle WebView2 helper process
/// out of RAM without touching the Rust audio core process.
#[cfg(target_os = "windows")]
fn trim_process_working_set(pid: u32) -> bool {
    use std::ffi::c_void;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_SET_QUOTA: u32 = 0x0100;

    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn K32EmptyWorkingSet(process: *mut c_void) -> i32;
    }

    unsafe {
        let mut handle = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA, 0, pid);
        if handle.is_null() {
            handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA,
                0,
                pid,
            );
        }
        if handle.is_null() {
            return false;
        }
        let ok = K32EmptyWorkingSet(handle);
        let _ = CloseHandle(handle);
        ok != 0
    }
}

#[cfg(not(target_os = "windows"))]
fn trim_process_working_set(_pid: u32) -> bool {
    false
}

struct PerfState {
    tree: Vec<Pid>,
    refreshed: Option<Instant>,
    system: System,
    self_pid: Pid,
    last_rx_bytes: u64,
    last_sample_at: Instant,
    cached_stats: CacheStats,
    last_cache_refresh: Instant,
}

/// Samples Sonora's own process tree (Rust core + child WebView2 helpers),
/// real app download speed, and disk cache sizes with minimal overhead.
pub struct PerfCollector {
    state: Mutex<PerfState>,
}

impl PerfCollector {
    pub fn new() -> Self {
        let system = System::new();
        let self_pid = Pid::from_u32(std::process::id());
        let now = Instant::now();
        Self {
            state: Mutex::new(PerfState {
                tree: vec![self_pid],
                refreshed: None,
                system,
                self_pid,
                last_rx_bytes: total_net_rx_bytes(),
                last_sample_at: now,
                cached_stats: CacheStats::default(),
                last_cache_refresh: now - Duration::from_secs(10),
            }),
        }
    }

    pub async fn sample(&self, audio: &AudioEngine, cache: &CacheManager) -> PerfMetrics {
        let snap = audio.snapshot().await;
        let underrun_count = audio.underrun_count();
        let now_rx = total_net_rx_bytes();
        let now = Instant::now();

        let (
            cpu_total_percent,
            cpu_core_percent,
            mem_total_bytes,
            mem_core_bytes,
            net_rx_bytes_per_sec,
            cache_stats,
        ) = {
            let Ok(mut st) = self.state.lock() else {
                return PerfMetrics {
                    cpu_total_percent: 0.0,
                    cpu_core_percent: 0.0,
                    mem_total_bytes: 0,
                    mem_core_bytes: 0,
                    audio_cache_bytes: 0,
                    cover_cache_bytes: 0,
                    net_rx_bytes_per_sec: 0,
                    playback_state: snap.state,
                    codec_label: snap.quality.as_ref().map(|q| q.codec_label.clone()),
                    sample_rate: snap.quality.as_ref().map(|q| q.sample_rate),
                    underrun_count,
                    underrun_ms: audio.underrun_ms(),
                };
            };

            if st
                .refreshed
                .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(30))
            {
                st.system.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );

                // Build parent -> children map to include WebView2 subprocesses spawned by Sonora.
                let mut children_map: HashMap<Pid, Vec<Pid>> = HashMap::new();
                for (pid, proc_info) in st.system.processes() {
                    if let Some(parent) = proc_info.parent() {
                        children_map.entry(parent).or_default().push(*pid);
                    }
                }

                let mut tree_pids: HashSet<Pid> = HashSet::new();
                let mut stack = vec![st.self_pid];
                while let Some(pid) = stack.pop() {
                    if tree_pids.insert(pid) {
                        if let Some(kids) = children_map.get(&pid) {
                            for &kid in kids {
                                stack.push(kid);
                            }
                        }
                    }
                }

                st.tree = tree_pids.into_iter().collect();
                st.refreshed = Some(now);
            } else {
                let PerfState { system, tree, .. } = &mut *st;
                system.refresh_processes_specifics(
                    ProcessesToUpdate::Some(tree),
                    true,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );
            }

            let core_count = std::thread::available_parallelism()
                .map(|n| n.get() as f32)
                .unwrap_or(1.0)
                .max(1.0);

            let mut cpu_total_raw = 0.0_f32;
            let mut cpu_core_raw = 0.0_f32;
            let mut mem_total = 0_u64;
            let mut mem_core = 0_u64;

            for &pid in &st.tree {
                if let Some(proc_info) = st.system.process(pid) {
                    let c = proc_info.cpu_usage();
                    let m = query_private_working_set_bytes(pid.as_u32())
                        .unwrap_or_else(|| proc_info.memory());
                    cpu_total_raw += c;
                    mem_total = mem_total.saturating_add(m);
                    if pid == st.self_pid {
                        cpu_core_raw = c;
                        mem_core = m;
                    }
                }
            }

            let elapsed = now.duration_since(st.last_sample_at).as_secs_f64();
            let delta_rx = now_rx.saturating_sub(st.last_rx_bytes);
            let speed = if elapsed > 0.05 {
                (delta_rx as f64 / elapsed).round() as u64
            } else {
                0
            };
            st.last_rx_bytes = now_rx;
            st.last_sample_at = now;

            if now.duration_since(st.last_cache_refresh) >= Duration::from_secs(2) {
                if let Ok(stats) = cache.monitor_stats() {
                    st.cached_stats = stats;
                }
                st.last_cache_refresh = now;
            }

            (
                cpu_total_raw / core_count,
                cpu_core_raw / core_count,
                mem_total,
                mem_core,
                speed,
                st.cached_stats.clone(),
            )
        };

        PerfMetrics {
            cpu_total_percent,
            cpu_core_percent,
            mem_total_bytes,
            mem_core_bytes,
            audio_cache_bytes: cache_stats.audio_bytes,
            cover_cache_bytes: cache_stats.cover_bytes,
            net_rx_bytes_per_sec,
            playback_state: snap.state,
            codec_label: snap.quality.as_ref().map(|q| q.codec_label.clone()),
            sample_rate: snap.quality.as_ref().map(|q| q.sample_rate),
            underrun_count,
            underrun_ms: audio.underrun_ms(),
        }
    }

    /// Trims working sets of descendant WebView2 helper processes while sparing
    /// `self_pid` so the realtime Rust audio pipeline never soft-faults.
    pub fn trim_idle_webview_memory(&self) -> usize {
        let Ok(mut st) = self.state.lock() else {
            return 0;
        };
        st.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );

        let mut children_map: HashMap<Pid, Vec<Pid>> = HashMap::new();
        for (pid, proc_info) in st.system.processes() {
            if let Some(parent) = proc_info.parent() {
                children_map.entry(parent).or_default().push(*pid);
            }
        }

        let mut tree_pids: HashSet<Pid> = HashSet::new();
        let mut stack = vec![st.self_pid];
        while let Some(pid) = stack.pop() {
            if tree_pids.insert(pid) {
                if let Some(kids) = children_map.get(&pid) {
                    for &kid in kids {
                        stack.push(kid);
                    }
                }
            }
        }

        let mut trimmed = 0usize;
        for pid in tree_pids {
            if pid == st.self_pid {
                continue;
            }
            if trim_process_working_set(pid.as_u32()) {
                trimmed += 1;
            }
        }
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_private_working_set_returns_positive_bytes() {
        let bytes = query_private_working_set_bytes(std::process::id());
        assert!(
            bytes.is_some(),
            "expected K32GetProcessMemoryInfo to succeed"
        );
        assert!(bytes.unwrap() > 0, "expected private working set > 0");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_empty_working_set_succeeds() {
        assert!(trim_process_working_set(std::process::id()));
    }
}
