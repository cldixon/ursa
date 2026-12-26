//! How much memory a session's SQL operators may take: the default of
//! `datafusion.runtime.memory_limit` (URSA-231).
//!
//! DataFusion's own default is no limit at all, and an operator only spills
//! to disk, or gives an error, when a limit is met. A `GROUP BY` of more
//! groups than fit in memory therefore took the process down. As DuckDB
//! does, a session now starts with a limit of 80% of the memory there is for
//! the process ([`available`]): the machine's, or less where a container (a
//! cgroup) or `ulimit -v` allows less. `SET datafusion.runtime.memory_limit`
//! takes its place, and `RESET` brings it back ([`reset_limit`]).
//!
//! **What counts.** What DataFusion's operators, a shared CTE and the graph
//! generators hold. A graph index, an algorithm's working memory and the
//! results kept ([`crate::graph`]) do not count, so a graph whose index is
//! larger than the limit is queried as before.
//!
//! **What is counted may be more than what is held.** Operators add up their
//! batches, and batches that are slices of one large array each count as the
//! whole array. Adding them up to a limit that was not asked for would refuse
//! queries that fit in memory easily. So where the count is past the default
//! limit, the process's real size decides ([`DefaultPool`]).
//! A limit that was `SET` is DataFusion's own and goes by the count alone.
//!
//! **An operator that can spill starts to at half the limit.** One that groups
//! doubles its hash tables as they fill, every partition's at about the same
//! time, holding the old ones until the new are filled, and asks for the
//! memory only once it has it. 59 million groups that took 2.2 GB came to
//! 4.5 GB while the tables doubled, and aborted under a limit of 80%. So those
//! that can spill have half the limit together, and each its even part of that
//! whatever the others hold, for none can do with nothing. An operator that
//! cannot spill has what is left of the whole limit, and gives an error past
//! it.
//!
//! **One pool for the process.** The memory is the process's, so all its
//! sessions under the default limit (those of `ursa serve`) share it.
//!
//! In the browser nothing changes: there is no limit, no way to ask how much
//! memory there is, and no disk to spill to. Nor is there one on a system
//! whose memory cannot be read.

use std::fmt;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};

use datafusion::error::{DataFusionError, Result};
use datafusion::execution::memory_pool::{
    human_readable_size, MemoryConsumer, MemoryLimit, MemoryPool, MemoryReservation,
    TrackConsumersPool,
};
use datafusion::execution::runtime_env::{RuntimeEnv, RuntimeEnvBuilder};
use datafusion::execution::SessionStateBuilder;
use datafusion::prelude::SessionContext;

/// The setting this is the default of.
pub const SETTING: &str = "datafusion.runtime.memory_limit";

/// The default limit's percentage of the memory there is, as in DuckDB.
const SHARE: u64 = 80;

/// The percentage of the memory there is past which an operator that can
/// spill is to. Its tables may take 2.4 times as much while they double.
const SPILL_SHARE: u64 = 40;

/// The consumers an error names, as under a limit that was `SET`.
const NAMED_CONSUMERS: NonZeroUsize = NonZeroUsize::new(5).unwrap();

/// The process's pool under the default limit, if there is one.
static DEFAULT: LazyLock<Option<Arc<dyn MemoryPool>>> = LazyLock::new(|| {
    let pool = DefaultPool::new(available()?);
    Some(Arc::new(TrackConsumersPool::new(pool, NAMED_CONSUMERS)))
});

/// The memory the process may use.
struct Available {
    bytes: u64,
    /// How much of it the process takes now, if that can be read.
    taken: fn() -> Option<u64>,
}

/// `share` percent of `available` bytes.
fn share_of(available: u64, share: u64) -> usize {
    usize::try_from(available / 100 * share).unwrap_or(usize::MAX)
}

/// The runtime of a new session: DataFusion's, with the default limit.
pub(crate) fn runtime() -> Arc<RuntimeEnv> {
    let mut runtime = RuntimeEnvBuilder::new();
    runtime.memory_pool = DEFAULT.clone();
    Arc::new(
        runtime
            .build()
            .expect("a runtime with DataFusion's defaults cannot fail"),
    )
}

/// `RESET datafusion.runtime.memory_limit`: back to the default limit, where
/// DataFusion's own `RESET` would take every limit off.
pub fn reset_limit(ctx: &SessionContext) -> Result<()> {
    let state = ctx.state_ref();
    let mut state = state.write();
    let mut runtime = RuntimeEnvBuilder::from_runtime_env(state.runtime_env());
    runtime.memory_pool = DEFAULT.clone();
    *state = SessionStateBuilder::from(state.clone())
        .with_runtime_env(Arc::new(runtime.build()?))
        .build();
    Ok(())
}

/// A pool that refuses memory past its limit, unless the process is in fact
/// smaller than that (see the module's documentation).
struct DefaultPool {
    limit: usize,
    /// The limit for what can spill, together.
    spill_limit: usize,
    /// The bytes counted, and those of them that can spill.
    counted: AtomicUsize,
    can_spill: AtomicUsize,
    /// How many consumers can spill.
    spillers: AtomicUsize,
    /// What the process takes of the memory now, where it can be read.
    taken: fn() -> Option<u64>,
}

impl DefaultPool {
    fn new(available: Available) -> Self {
        let Available { bytes, taken } = available;
        let limit = share_of(bytes, SHARE);
        Self {
            limit,
            spill_limit: share_of(bytes, SPILL_SHARE),
            counted: AtomicUsize::new(0),
            can_spill: AtomicUsize::new(0),
            spillers: AtomicUsize::new(0),
            taken,
        }
    }

    /// The bytes `reservation` may still have, if those are fewer than
    /// `additional`.
    fn short_of(&self, reservation: &MemoryReservation, additional: usize) -> Option<usize> {
        let mut left = self.limit.saturating_sub(self.counted.load(Relaxed));
        let mut limit = self.limit;
        if reservation.consumer().can_spill() {
            let together = self
                .spill_limit
                .saturating_sub(self.can_spill.load(Relaxed));
            let part = self.spill_limit / self.spillers.load(Relaxed).max(1);
            left = left.min(together.max(part.saturating_sub(reservation.size())));
            limit = self.spill_limit;
        }
        if additional <= left {
            return None;
        }
        let fits = |taken: u64| taken.saturating_add(additional as u64) <= limit as u64;
        (!(self.taken)().is_some_and(fits)).then_some(left)
    }
}

impl MemoryPool for DefaultPool {
    fn name(&self) -> &str {
        "default"
    }

    fn register(&self, consumer: &MemoryConsumer) {
        if consumer.can_spill() {
            self.spillers.fetch_add(1, Relaxed);
        }
    }

    fn unregister(&self, consumer: &MemoryConsumer) {
        if consumer.can_spill() {
            self.spillers.fetch_sub(1, Relaxed);
        }
    }

    fn grow(&self, reservation: &MemoryReservation, additional: usize) {
        self.counted.fetch_add(additional, Relaxed);
        if reservation.consumer().can_spill() {
            self.can_spill.fetch_add(additional, Relaxed);
        }
    }

    fn shrink(&self, reservation: &MemoryReservation, shrink: usize) {
        self.counted.fetch_sub(shrink, Relaxed);
        if reservation.consumer().can_spill() {
            self.can_spill.fetch_sub(shrink, Relaxed);
        }
    }

    fn try_grow(&self, reservation: &MemoryReservation, additional: usize) -> Result<()> {
        if let Some(left) = self.short_of(reservation, additional) {
            return Err(DataFusionError::ResourcesExhausted(format!(
                "Failed to allocate additional {} for {} with {} already allocated for this \
                 reservation - {} remain available for the total memory pool: {self}",
                human_readable_size(additional),
                reservation.consumer().name(),
                human_readable_size(reservation.size()),
                human_readable_size(left),
            )));
        }
        // Another partition may have been let through by the same count: the
        // limit has the room for a batch more.
        self.grow(reservation, additional);
        Ok(())
    }

    fn reserved(&self) -> usize {
        self.counted.load(Relaxed)
    }

    fn memory_limit(&self) -> MemoryLimit {
        MemoryLimit::Finite(self.limit)
    }
}

impl fmt::Display for DefaultPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "default(used: {}, pool_size: {})",
            human_readable_size(self.reserved()),
            human_readable_size(self.limit)
        )
    }
}

impl fmt::Debug for DefaultPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// The memory the process may use, if that can be read.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn available() -> Option<Available> {
    use rustix::process::{getrlimit, Resource};
    let machine = linux::kib_of(&read("/proc/meminfo")?, "MemTotal:")?;
    let of = read("/proc/self/cgroup").unwrap_or_default();
    let group = linux::cgroup_limit(&of, |path| read(&format!("/sys/fs/cgroup/{path}")));
    let memory = group.map_or(machine, |limit| machine.min(limit));
    // `ulimit -v`: past it an allocation fails, and the process aborts. It
    // counts addresses, used or not.
    Some(match getrlimit(Resource::As).current {
        Some(bytes) if bytes < memory => Available {
            bytes,
            taken: addresses,
        },
        _ => Available {
            bytes: memory,
            taken: resident,
        },
    })
}

/// The bytes of addresses the process has now.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn addresses() -> Option<u64> {
    let pages = linux::all_pages(&read("/proc/self/statm")?)?;
    Some(pages.saturating_mul(rustix::param::page_size() as u64))
}

/// The bytes the process holds in memory now, but for mapped files, whose
/// pages the system takes back when it needs them.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn resident() -> Option<u64> {
    let pages = linux::anonymous_pages(&read("/proc/self/statm")?)?;
    Some(pages.saturating_mul(rustix::param::page_size() as u64))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// What the files Linux says these things in mean.
#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux {
    /// The value of the line `name` of `/proc/meminfo`, in bytes.
    pub(super) fn kib_of(meminfo: &str, name: &str) -> Option<u64> {
        let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
        let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
        kib.checked_mul(1024)
    }

    /// The pages of addresses, of `/proc/self/statm`.
    pub(super) fn all_pages(statm: &str) -> Option<u64> {
        statm.split_whitespace().next()?.parse().ok()
    }

    /// The pages resident and not shared, of `/proc/self/statm`.
    pub(super) fn anonymous_pages(statm: &str) -> Option<u64> {
        let mut fields = statm.split_whitespace().skip(1);
        let resident: u64 = fields.next()?.parse().ok()?;
        let shared: u64 = fields.next()?.parse().ok()?;
        Some(resident.saturating_sub(shared))
    }

    /// The least memory limit of the process's cgroup and the groups around
    /// it. `of` is `/proc/self/cgroup`, and `read` reads a file under
    /// `/sys/fs/cgroup`. In a container the group's path may be the host's,
    /// and only the groups around it there: the outermost is then the
    /// container's own.
    pub(super) fn cgroup_limit(of: &str, read: impl Fn(&str) -> Option<String>) -> Option<u64> {
        let mut least: Option<u64> = None;
        for line in of.lines() {
            // `0::/path` (version 2), or `4:memory:/path` (version 1).
            let mut fields = line.splitn(3, ':').skip(1);
            let (Some(controllers), Some(group)) = (fields.next(), fields.next()) else {
                continue;
            };
            let (base, file) = if controllers.is_empty() {
                ("", "memory.max")
            } else if controllers.split(',').any(|c| c == "memory") {
                ("memory/", "memory.limit_in_bytes")
            } else {
                continue;
            };
            let mut group = group.trim_matches('/');
            loop {
                let around = if group.is_empty() { "" } else { "/" };
                // No limit is `max` in version 2, and in version 1 a number
                // larger than any memory.
                let limit = read(&format!("{base}{group}{around}{file}"))
                    .and_then(|limit| limit.trim().parse().ok());
                least = [least, limit].into_iter().flatten().min();
                if group.is_empty() {
                    break;
                }
                group = group.rsplit_once('/').map_or("", |(outer, _)| outer);
            }
        }
        least
    }
}

/// The memory the process may use, if that can be read.
#[cfg(target_vendor = "apple")]
fn available() -> Option<Available> {
    // SAFETY: `sysconf` takes no pointers; it gives -1 for what it does not know.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    let pages = u64::try_from(pages).ok().filter(|&pages| pages > 0)?;
    Some(Available {
        bytes: pages.checked_mul(rustix::param::page_size() as u64)?,
        taken: resident,
    })
}

/// The bytes the process holds in memory now, but for mapped files.
#[cfg(target_vendor = "apple")]
fn resident() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v0>::zeroed();
    let pid = i32::try_from(std::process::id()).ok()?;
    // SAFETY: flavor `RUSAGE_INFO_V0` writes one `rusage_info_v0` where the
    // pointer points, which has the room, and every value of it is valid.
    let usage = unsafe {
        let to = usage.as_mut_ptr().cast::<libc::rusage_info_t>();
        if libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V0, to) != 0 {
            return None;
        }
        usage.assume_init()
    };
    Some(usage.ri_phys_footprint)
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn available() -> Option<Available> {
    None
}

#[cfg(test)]
mod tests {
    use datafusion::arrow::util::pretty::pretty_format_batches;
    use datafusion::prelude::SessionConfig;

    use super::*;

    fn pool(bytes: u64, taken: fn() -> Option<u64>) -> Arc<dyn MemoryPool> {
        Arc::new(DefaultPool::new(Available { bytes, taken }))
    }

    #[test]
    fn memory_counted_twice_is_not_refused_while_the_process_is_small() {
        let pool = pool(1000, || Some(200));
        let held = MemoryConsumer::new("a join").register(&pool);
        for _ in 0..10 {
            held.try_grow(500).unwrap();
        }
        assert_eq!(pool.reserved(), 5000);
        // More than there is room for, whatever is counted.
        assert!(held.try_grow(601).is_err());
        held.free();
        assert_eq!(pool.reserved(), 0);
    }

    #[test]
    fn past_the_limit_memory_is_refused_when_the_process_is_that_large_or_cannot_say() {
        for resident in [(|| Some(750)) as fn() -> Option<u64>, || None] {
            let pool = pool(1000, resident);
            let held = MemoryConsumer::new("a join").register(&pool);
            held.try_grow(800).unwrap();
            let e = held.try_grow(51).unwrap_err();
            assert!(crate::user_message(&e).contains(SETTING), "{e}");
            assert_eq!(pool.reserved(), 800);
        }
    }

    #[test]
    fn an_operator_that_can_spill_is_to_before_the_memory_is_all_taken() {
        let pool = pool(100, || Some(90));
        let groups = MemoryConsumer::new("a GROUP BY").with_can_spill(true);
        let groups = groups.register(&pool);
        groups.try_grow(40).unwrap();
        assert!(groups.try_grow(1).is_err());
        // Another has its even part all the same, and what cannot spill the rest.
        let sort = MemoryConsumer::new("a sort").with_can_spill(true);
        let sort = sort.register(&pool);
        sort.try_grow(20).unwrap();
        assert!(sort.try_grow(1).is_err());
        let join = MemoryConsumer::new("a join").register(&pool);
        join.try_grow(20).unwrap();
        assert!(join.try_grow(1).is_err());
        drop((groups, sort));
        join.try_grow(60).unwrap();
        // What a join holds is not taken from the spilling operators' half,
        // but the whole limit holds for them too.
        let groups = MemoryConsumer::new("a GROUP BY").with_can_spill(true);
        assert!(groups.register(&pool).try_grow(1).is_err());
        join.shrink(20);
        let groups = MemoryConsumer::new("a GROUP BY").with_can_spill(true);
        groups.register(&pool).try_grow(20).unwrap();
        drop(join);
        assert_eq!(pool.reserved(), 0);
    }

    #[test]
    fn a_session_has_the_default_limit_and_reset_brings_it_back() {
        let ctx = crate::new_session();
        let limit = |ctx: &SessionContext| match ctx.runtime_env().memory_pool.memory_limit() {
            MemoryLimit::Finite(limit) => Some(limit),
            _ => None,
        };
        let expected = available().map(|available| share_of(available.bytes, SHARE));
        assert_eq!(limit(&ctx), expected);
        let unlimited = RuntimeEnvBuilder::new().build().unwrap();
        let state = SessionStateBuilder::from(ctx.state())
            .with_runtime_env(Arc::new(unlimited))
            .build();
        *ctx.state_ref().write() = state;
        assert_eq!(limit(&ctx), None);
        reset_limit(&ctx).unwrap();
        assert_eq!(limit(&ctx), expected);
    }

    /// A session with the default limit of a machine of `bytes`, all taken.
    fn session(bytes: u64) -> SessionContext {
        let pool = TrackConsumersPool::new(
            DefaultPool::new(Available {
                bytes,
                taken: || None,
            }),
            NAMED_CONSUMERS,
        );
        let runtime = RuntimeEnvBuilder::new().with_memory_pool(Arc::new(pool));
        let ctx = crate::new_session_with_config(SessionConfig::new().with_target_partitions(4));
        let state = SessionStateBuilder::from(ctx.state())
            .with_runtime_env(Arc::new(runtime.build().unwrap()))
            .build();
        *ctx.state_ref().write() = state;
        ctx
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_group_by_of_more_groups_than_fit_gives_the_same_rows() {
        let sql = "SELECT count(*), sum(c), sum(k), max(l) FROM (
                     SELECT value * 7 % 300007 AS k, 'group ' || (value % 300000) AS l, count(*) AS c
                     FROM generate_series(1, 600000) GROUP BY 1, 2)";
        let run = |ctx: SessionContext| async move {
            let rows = ctx.sql(sql).await.unwrap().collect().await.unwrap();
            let plan = format!("EXPLAIN ANALYZE {sql}");
            let plan = ctx.sql(&plan).await.unwrap().collect().await.unwrap();
            let text = |batches: &[_]| pretty_format_batches(batches).unwrap().to_string();
            let spilled = text(&plan)
                .split("spill_count=")
                .skip(1)
                .any(|n| !n.starts_with('0'));
            assert_eq!(ctx.runtime_env().memory_pool.reserved(), 0);
            (text(&rows), spilled)
        };
        let (expected, spilled) = run(session(4 << 30)).await;
        assert!(!spilled);
        assert_eq!(run(session(64 << 20)).await, (expected, true));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_join_that_cannot_spill_is_an_error_that_names_the_setting() {
        let ctx = session(8 << 20);
        let sql = "SELECT count(*) FROM generate_series(1, 2000000) a(x)
                   JOIN generate_series(1, 2000000) b(y) ON x = y";
        let e = ctx.sql(sql).await.unwrap().collect().await.unwrap_err();
        let message = crate::user_message(&e);
        assert!(message.contains("HashJoinInput"), "{message}");
        assert!(
            message.contains(&format!("SET {SETTING} = '16G'")),
            "{message}"
        );
        // The session goes on, with all of its memory once the other
        // partitions have stopped.
        let pool = Arc::clone(&ctx.runtime_env().memory_pool);
        for _ in 0..1000 {
            if pool.reserved() == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(pool.reserved(), 0);
        ctx.sql("SELECT 1").await.unwrap().collect().await.unwrap();
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    #[test]
    fn the_machines_memory_and_the_process_size_can_be_read() {
        let available = available().unwrap().bytes;
        assert!(available > 100 << 20, "{available}");
        let before = resident().unwrap();
        assert!((1 << 16..available).contains(&before), "{before}");
        let held = std::hint::black_box(vec![1u8; 64 << 20]);
        let after = resident().unwrap();
        assert!(after >= before + (32 << 20), "{before} {after}");
        drop(held);
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    mod linux {
        use std::collections::HashMap;

        use super::super::linux::*;

        #[test]
        fn the_machines_memory_is_read_from_meminfo() {
            let meminfo = "MemTotal:       16384000 kB\nMemFree:          1024 kB\n";
            assert_eq!(kib_of(meminfo, "MemTotal:"), Some(16_384_000 << 10));
            assert_eq!(kib_of(meminfo, "SwapTotal:"), None);
        }

        #[test]
        fn mapped_files_are_not_the_processs_own_memory() {
            assert_eq!(anonymous_pages("9000 700 200 5 0 400 0\n"), Some(500));
            assert_eq!(anonymous_pages(""), None);
            assert_eq!(all_pages("9000 700 200 5 0 400 0\n"), Some(9000));
        }

        fn limit(of: &str, files: &[(&str, &str)]) -> Option<u64> {
            let files: HashMap<_, _> = files.iter().copied().collect();
            cgroup_limit(of, |path| files.get(path).map(|text| text.to_string()))
        }

        #[test]
        fn the_least_limit_of_the_cgroups_around_the_process_holds() {
            let files = [
                ("a/b/memory.max", "max\n"),
                ("a/memory.max", "4000\n"),
                ("memory.max", "9000\n"),
            ];
            assert_eq!(limit("0::/a/b\n", &files), Some(4000));
            assert_eq!(limit("0::/\n", &files), Some(9000));
            assert_eq!(limit("0::/a/b\n", &files[..1]), None);
            // Version 1.
            let files = [
                ("memory/docker/x/memory.limit_in_bytes", "5000\n"),
                ("memory/memory.limit_in_bytes", "9223372036854771712\n"),
                ("cpu/docker/x/memory.limit_in_bytes", "1\n"),
            ];
            let of = "5:cpu:/docker/x\n4:hugetlb,memory:/docker/x\n0::/\n";
            assert_eq!(limit(of, &files), Some(5000));
        }

        #[test]
        fn in_a_container_that_does_not_see_its_own_cgroup_the_outermost_holds() {
            let files = [("memory.max", "7000\n")];
            assert_eq!(limit("0::/docker/0123\n", &files), Some(7000));
            assert_eq!(limit("", &files), None);
        }
    }
}
