use crate::storage::{self, Drive, Volume};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, Users};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Identity {
    pub pid: u32,
    pub started: u64,
    pub uid: Option<u32>,
    start_ticks: Option<u64>,
}

#[derive(Clone)]
pub struct Process {
    pub id: Identity,
    pub name: String,
    pub user: String,
    pub cpu: f32,
    pub rss: u64,
    pub state: String,
    pub parent: Option<u32>,
    pub runtime: u64,
    pub executable: Option<PathBuf>,
    group: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sample {
    Panel,
    Processes,
    Storage,
}

impl Sample {
    pub fn interval(self) -> Duration {
        Duration::from_secs(match self {
            Self::Panel => 2,
            Self::Processes => 4,
            Self::Storage => 10,
        })
    }
}

pub struct PanelMetrics {
    pub sampled_at: Instant,
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub ram_total: u64,
    pub ram_available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

pub struct Snapshot {
    pub sample: Sample,
    pub panel: Option<PanelMetrics>,
    pub processes: Option<Vec<Process>>,
    pub storage: Option<(Vec<Volume>, Vec<Drive>)>,
}

pub fn monitor() -> (mpsc::SyncSender<Sample>, mpsc::Receiver<Snapshot>) {
    let (request, requests) = mpsc::sync_channel(1);
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut system = System::new();
        let mut processes = ProcessSampler::new();
        let mut previous = None;
        let mut last_processes: Option<Instant> = None;
        let mut last_storage: Option<Instant> = None;
        while let Ok(sample) = requests.recv() {
            let now = Instant::now();
            let changed = previous != Some(sample);
            let sample_processes = sample == Sample::Processes
                || (sample == Sample::Panel
                    && (changed
                        || last_processes
                            .is_none_or(|last| now - last >= Sample::Processes.interval())));
            let sample_storage = sample == Sample::Storage
                || (sample == Sample::Panel
                    && (changed
                        || last_storage
                            .is_none_or(|last| now - last >= Sample::Storage.interval())));
            if sample == Sample::Panel || sample_processes {
                system.refresh_cpu_usage();
            }
            let panel = (sample == Sample::Panel).then(|| {
                system.refresh_memory();
                PanelMetrics {
                    sampled_at: now,
                    cpu: system.global_cpu_usage(),
                    cores: system.cpus().iter().map(|cpu| cpu.cpu_usage()).collect(),
                    ram_total: system.total_memory(),
                    ram_available: system.available_memory(),
                    swap_total: system.total_swap(),
                    swap_used: system.used_swap(),
                }
            });
            let processes = sample_processes.then(|| {
                last_processes = Some(now);
                processes.refresh(&mut system, now)
            });
            let storage = sample_storage.then(|| {
                last_storage = Some(now);
                (storage::volumes(), storage::drives())
            });
            previous = Some(sample);
            if sender
                .send(Snapshot {
                    sample,
                    panel,
                    processes,
                    storage,
                })
                .is_err()
            {
                break;
            }
        }
    });
    (request, receiver)
}

struct ProcessSampler {
    uid: u32,
    usernames: HashMap<u32, String>,
    users_refreshed: Option<Instant>,
    groups: HashMap<Identity, Option<String>>,
}

impl ProcessSampler {
    fn new() -> Self {
        Self {
            uid: current_uid(),
            usernames: HashMap::new(),
            users_refreshed: None,
            groups: HashMap::new(),
        }
    }

    fn refresh(&mut self, system: &mut System, now: Instant) -> Vec<Process> {
        if self
            .users_refreshed
            .is_none_or(|last| now - last >= Duration::from_secs(60))
        {
            self.usernames = Users::new_with_refreshed_list()
                .list()
                .iter()
                .map(|user| (**user.id(), user.name().to_owned()))
                .collect();
            self.users_refreshed = Some(now);
        }
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .without_tasks()
                .with_cpu()
                .with_memory()
                .with_user(UpdateKind::OnlyIfNotSet)
                .with_exe(UpdateKind::OnlyIfNotSet),
        );
        let core_count = system.cpus().len().max(1) as f32;
        let mut live = HashSet::new();
        let rows = system
            .processes()
            .values()
            .map(|process| {
                let pid = process.pid().as_u32();
                let uid = process.user_id().map(|uid| **uid);
                let id = Identity {
                    pid,
                    started: process.start_time(),
                    uid,
                    start_ticks: if uid == Some(self.uid) {
                        start_ticks(pid)
                    } else {
                        None
                    },
                };
                live.insert(id);
                let executable = process.exe();
                let group = self
                    .groups
                    .entry(id)
                    .or_insert_with(|| group_key(id, executable))
                    .clone();
                Process {
                    id,
                    name: process_name(process.name(), executable),
                    user: uid.map_or_else(
                        || "—".into(),
                        |uid| {
                            self.usernames
                                .get(&uid)
                                .cloned()
                                .unwrap_or_else(|| uid.to_string())
                        },
                    ),
                    cpu: (process.cpu_usage() / core_count).clamp(0., 100.),
                    rss: process.memory(),
                    state: process_state(process.status()).into(),
                    parent: process.parent().map(Pid::as_u32),
                    runtime: process.run_time(),
                    executable: executable.map(Path::to_path_buf),
                    group,
                }
            })
            .collect();
        self.groups.retain(|id, _| live.contains(id));
        rows
    }
}

fn process_name(name: &std::ffi::OsStr, executable: Option<&Path>) -> String {
    let displayed = name.to_string_lossy();
    if name.len() == 15
        && let Some(basename) = executable.and_then(Path::file_name)
    {
        let basename = basename.to_string_lossy();
        if basename.starts_with(displayed.as_ref()) {
            return basename.into_owned();
        }
    }
    displayed.into_owned()
}

fn process_state(status: sysinfo::ProcessStatus) -> &'static str {
    use sysinfo::ProcessStatus::*;
    match status {
        Run => "En ejecución",
        Sleep | Idle => "En espera",
        Stop | Tracing => "Detenido",
        Zombie => "Zombi",
        Dead => "Finalizado",
        UninterruptibleDiskSleep => "Espera de E/S",
        _ => "Desconocido",
    }
}

#[derive(Clone)]
pub struct ApplicationGroup {
    pub key: String,
    pub name: String,
    pub user: String,
    pub cpu: f32,
    pub processes: Vec<Identity>,
}

fn group_key(id: Identity, executable: Option<&Path>) -> Option<String> {
    let (Some(uid), Some(executable)) = (id.uid, executable) else {
        return None;
    };
    // systemd can identify a desktop application even if it runs different binaries.
    if let Ok(cgroup) = fs::read_to_string(format!("/proc/{}/cgroup", id.pid)) {
        for scope in cgroup.lines().filter_map(|line| line.rsplit('/').next()) {
            if scope.starts_with("app-") && scope.ends_with(".scope") {
                return Some(format!("{uid}/scope/{scope}"));
            }
        }
    }
    let file = executable.file_name()?.to_string_lossy();
    if ["python", "node", "java", "ruby", "bash", "sh"]
        .iter()
        .any(|name| file.starts_with(name))
    {
        // Interpreters can run unrelated applications under the same executable.
        return None;
    }
    Some(format!("{uid}/exe/{}", executable.display()))
}

pub fn applications(processes: &[Process]) -> Vec<ApplicationGroup> {
    let mut groups = BTreeMap::new();
    for process in processes {
        let Some(key) = &process.group else { continue };
        let entry = groups.entry(key.clone()).or_insert_with(|| {
            let name = process
                .executable
                .as_ref()
                .and_then(|path| path.file_name())
                .map_or_else(
                    || process.name.clone(),
                    |name| name.to_string_lossy().into_owned(),
                );
            (
                ApplicationGroup {
                    key: key.clone(),
                    name,
                    user: process.user.clone(),
                    cpu: 0.,
                    processes: Vec::new(),
                },
                process.id.pid,
            )
        });
        if process.id.pid < entry.1 {
            entry.0.name = process
                .executable
                .as_ref()
                .and_then(|path| path.file_name())
                .map_or_else(
                    || process.name.clone(),
                    |name| name.to_string_lossy().into_owned(),
                );
            entry.1 = process.id.pid;
        }
        entry.0.cpu += process.cpu;
        entry.0.processes.push(process.id);
    }
    groups.into_values().map(|(group, _)| group).collect()
}

fn still_present(id: Identity) -> bool {
    if let Some(expected) = id.start_ticks {
        return start_ticks(id.pid) == Some(expected);
    }
    let pid = [Pid::from_u32(id.pid)];
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pid),
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_user(UpdateKind::Always),
    );
    system.process(pid[0]).is_some_and(|process| {
        process.start_time() == id.started && process.user_id().map(|uid| **uid) == id.uid
    })
}

pub struct Details {
    pub command: Option<String>,
    pub disk_io: Option<(u64, u64)>,
}

pub fn details(id: Identity) -> Option<Details> {
    if !still_present(id) {
        return None;
    }
    let command = fs::read(format!("/proc/{}/cmdline", id.pid))
        .ok()
        .and_then(|bytes| {
            let text = bytes
                .split(|byte| *byte == 0)
                .filter(|part| !part.is_empty())
                .map(String::from_utf8_lossy)
                .collect::<Vec<_>>()
                .join(" ");
            (!text.is_empty()).then_some(text)
        });
    let disk_io = fs::read_to_string(format!("/proc/{}/io", id.pid))
        .ok()
        .and_then(|text| {
            let counter = |key: &str| {
                text.lines()
                    .find_map(|line| line.strip_prefix(key)?.trim().parse::<u64>().ok())
            };
            Some((counter("read_bytes:")?, counter("write_bytes:")?))
        });
    still_present(id).then_some(Details { command, disk_io })
}

fn start_ticks(pid: u32) -> Option<u64> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    // The command field can itself contain whitespace or parentheses.
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

pub fn proportional_memory(ids: &[Identity]) -> (u64, usize) {
    let mut total = 0_u64;
    let mut count = 0;
    for id in ids {
        if !still_present(*id) {
            continue;
        }
        let Ok(rollup) = fs::read_to_string(format!("/proc/{}/smaps_rollup", id.pid)) else {
            continue;
        };
        if let Some(kib) = rollup.lines().find_map(|line| {
            line.strip_prefix("Pss:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        }) && still_present(*id)
        {
            total = total.saturating_add(kib.saturating_mul(1024));
            count += 1;
        }
    }
    (total, count)
}

fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and takes no pointers.
    unsafe { libc::geteuid() }
}

pub fn can_terminate(id: Identity) -> bool {
    id.pid > 1
        && id.pid != std::process::id()
        && id.uid == Some(current_uid())
        && id.start_ticks.is_some()
}

pub fn terminate(id: Identity) -> Result<(), String> {
    if !can_terminate(id) {
        return Err("Solo puedes finalizar otros procesos de tu usuario.".into());
    }
    // SAFETY: pidfd_open takes a numeric PID and flags; it returns a new file descriptor.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, id.pid, 0_u32) };
    if raw < 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    // SAFETY: pidfd_open succeeded and exclusively handed ownership of this descriptor to us.
    let fd = unsafe { OwnedFd::from_raw_fd(raw as i32) };
    if !still_present(id) {
        return Err("El proceso cambió o ya terminó.".into());
    }
    // SAFETY: the descriptor remains owned and a null siginfo requests default signal info.
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            libc::SIGTERM,
            std::ptr::null::<libc::siginfo_t>(),
            0_u32,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn sampling_only_reads_resources_needed_by_the_requested_view() {
        let (request, samples) = monitor();
        let sample = |view| {
            request.send(view).unwrap();
            samples.recv_timeout(Duration::from_secs(5)).unwrap()
        };
        let storage = sample(Sample::Storage);
        assert!(
            storage.storage.is_some() && storage.panel.is_none() && storage.processes.is_none()
        );
        let panel = sample(Sample::Panel);
        assert!(panel.panel.is_some() && panel.processes.is_some() && panel.storage.is_some());
        let next_panel = sample(Sample::Panel);
        assert!(
            next_panel.panel.is_some()
                && next_panel.processes.is_none()
                && next_panel.storage.is_none()
        );
        let processes = sample(Sample::Processes);
        assert!(
            processes.processes.is_some()
                && processes.panel.is_none()
                && processes.storage.is_none()
        );
        assert!(matches!(samples.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn sampling_does_not_count_threads_as_separate_processes() {
        let (tx, rx) = mpsc::channel();
        let held_thread = thread::spawn(move || {
            // SAFETY: gettid has no preconditions and takes no pointers.
            tx.send(unsafe { libc::gettid() } as u32).unwrap();
            thread::park();
        });
        let tid = rx.recv().unwrap();
        let (request, samples) = monitor();
        request.send(Sample::Processes).unwrap();
        let snapshot = samples.recv_timeout(Duration::from_secs(5));
        held_thread.thread().unpark();
        held_thread.join().unwrap();
        let processes = snapshot.unwrap().processes.unwrap();
        assert!(
            processes
                .iter()
                .any(|process| process.id.pid == std::process::id())
        );
        assert!(processes.iter().all(|process| process.id.pid != tid));
    }

    #[test]
    fn exits_only_the_process_with_the_selected_identity() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let pid = child.id();
        let ticks = start_ticks(pid).unwrap();
        let id = Identity {
            pid,
            started: 0,
            uid: Some(current_uid()),
            start_ticks: Some(ticks),
        };
        let refused = terminate(Identity {
            start_ticks: Some(ticks + 1),
            ..id
        });
        let alive = child.try_wait().unwrap().is_none();
        let sent = terminate(id);
        if sent.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().unwrap();
        assert!(refused.is_err() && alive);
        assert_eq!(status.signal(), Some(libc::SIGTERM));
        assert!(sent.is_ok());
    }
}
