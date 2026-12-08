//! Periodic host/manager-tree metrics. No process names, paths or interfaces
//! are persisted. Short-lived or reparented descendants can be missed.
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Instant,
};
use sysinfo::{Disks, Networks, Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Debug, Clone, Serialize)]
pub struct ResourceSample {
    pub ts: i64,
    pub host_cpu: Option<f64>,
    pub host_ram: u64,
    pub host_ram_total: u64,
    pub tree_cpu: Option<f64>,
    pub tree_ram: u64,
    pub tree_processes: usize,
    pub tree_read_bps: Option<u64>,
    pub tree_write_bps: Option<u64>,
    pub host_rx_bps: Option<u64>,
    pub host_tx_bps: Option<u64>,
    pub disk_available: Option<u64>,
    pub disk_total: Option<u64>,
}

type Counters = (u64, u64);
fn rates<K: Eq + std::hash::Hash>(
    previous: &HashMap<K, Counters>,
    current: &HashMap<K, Counters>,
    seconds: f64,
) -> Option<Counters> {
    if !(1.0..=45.0).contains(&seconds) {
        return None;
    }
    let mut a = 0u64;
    let mut b = 0u64;
    let mut matched = false;
    for (key, (x, y)) in current {
        if let Some((old_x, old_y)) = previous.get(key) {
            if x >= old_x && y >= old_y {
                a = a.saturating_add(x - old_x);
                b = b.saturating_add(y - old_y);
                matched = true;
            }
        }
    }
    matched.then_some(((a as f64 / seconds) as u64, (b as f64 / seconds) as u64))
}
pub(crate) struct Sampler {
    system: System,
    networks: Networks,
    disks: Disks,
    root: Pid,
    data_dir: PathBuf,
    previous: Option<Instant>,
    io: HashMap<(Pid, u64), Counters>,
    net: HashMap<String, Counters>,
}
impl Sampler {
    pub(crate) fn new(data_dir: PathBuf) -> Self {
        Self {
            system: System::new(),
            networks: Networks::new(),
            disks: Disks::new(),
            root: Pid::from_u32(std::process::id()),
            data_dir,
            previous: None,
            io: HashMap::new(),
            net: HashMap::new(),
        }
    }
    pub(crate) fn sample(&mut self) -> ResourceSample {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_disk_usage(),
        );
        self.networks.refresh(true);
        self.disks.refresh(true);
        let at = Instant::now();
        let seconds = self
            .previous
            .map(|p| at.duration_since(p).as_secs_f64())
            .unwrap_or(0.0);
        let ready = (1.0..=45.0).contains(&seconds);
        let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
        for (pid, p) in self.system.processes() {
            if let Some(parent) = p.parent() {
                // A reused parent PID must not adopt an older unrelated process.
                if self
                    .system
                    .process(parent)
                    .is_some_and(|pp| pp.start_time() <= p.start_time())
                {
                    children.entry(parent).or_default().push(*pid);
                }
            }
        }
        let mut todo = vec![self.root];
        let mut visited = HashSet::new();
        let mut io = HashMap::new();
        let mut ram = 0u64;
        let mut cpu = 0f64;
        let mut count = 0;
        while let Some(pid) = todo.pop() {
            if !visited.insert(pid) {
                continue;
            }
            if let Some(p) = self.system.process(pid) {
                count += 1;
                ram = ram.saturating_add(p.memory());
                cpu += f64::from(p.cpu_usage());
                let d = p.disk_usage();
                io.insert(
                    (pid, p.start_time()),
                    (d.total_read_bytes, d.total_written_bytes),
                );
            }
            if let Some(next) = children.get(&pid) {
                todo.extend(next);
            }
        }
        let net: HashMap<String, Counters> = self
            .networks
            .iter()
            .map(|(name, data)| {
                (
                    name.clone(),
                    (data.total_received(), data.total_transmitted()),
                )
            })
            .collect();
        let io_rate = rates(&self.io, &io, seconds);
        let net_rate = rates(&self.net, &net, seconds);
        self.previous = Some(at);
        self.io = io;
        self.net = net;
        let disk = self
            .disks
            .iter()
            .filter(|d| self.data_dir.starts_with(d.mount_point()))
            .max_by_key(|d| d.mount_point().components().count());
        let logical = self.system.cpus().len().max(1) as f64;
        ResourceSample {
            ts: super::now(),
            host_cpu: ready
                .then(|| f64::from(self.system.global_cpu_usage()).clamp(0.0, 100.0))
                .filter(|v| v.is_finite()),
            host_ram: self.system.used_memory(),
            host_ram_total: self.system.total_memory(),
            tree_cpu: ready
                .then(|| (cpu / logical).clamp(0.0, 100.0))
                .filter(|v| v.is_finite()),
            tree_ram: ram,
            tree_processes: count,
            tree_read_bps: io_rate.map(|v| v.0),
            tree_write_bps: io_rate.map(|v| v.1),
            host_rx_bps: net_rate.map(|v| v.0),
            host_tx_bps: net_rate.map(|v| v.1),
            disk_available: disk.map(|d| d.available_space()),
            disk_total: disk.map(|d| d.total_space()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counter_reset_and_sleep_are_not_spikes() {
        let old = HashMap::from([(1, (100, 200)), (2, (50, 50))]);
        let new = HashMap::from([(1, (150, 300)), (2, (1, 1)), (3, (9999, 9999))]);
        assert_eq!(rates(&old, &new, 10.0), Some((5, 10)));
        assert_eq!(rates(&old, &new, 60.0), None);
    }
}
