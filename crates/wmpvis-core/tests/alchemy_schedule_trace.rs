//! Checks Alchemy's scheduler against a `rand()` trace recorded from the original
//! mpvis.dll by the reference harness:
//!
//! ```text
//! harness/run.sh captures/rand-trace --frames 9000 --trace-rand
//! ```
//!
//! Each traced call carries a return-address chain, which tells us whether the
//! scheduler drew the value itself (`RandLong` and friends at known call sites in
//! `SelectEffects` / `CToleranceEffects::Render`) or an effect method did. The
//! scheduler under test is fed exactly the scheduler's values, in order, and must
//! use exactly as many per frame. Effect methods it invokes are compared with the
//! effect invocations visible in the trace.
//!
//! Skips (passes with a note) when the trace isn't there, because captures need
//! the original DLL, which isn't in the repository. Set `WMPVIS_RAND_TRACE` to use
//! another file.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wmpvis_core::Rand;
use wmpvis_core::alchemy::effect::{Effect, EffectBase};
use wmpvis_core::alchemy::effects::{Placeholder, REGISTRY};
use wmpvis_core::alchemy::render_data::RenderData;
use wmpvis_core::alchemy::schedule::Schedule;

const IMAGE_BASE: u32 = 0x4b0d_0000;

/// Return addresses (RVAs) right after the scheduler's own random draws.
const SCHEDULER_DRAW_SITES: [(u32, &str); 9] = [
    (0xb262, "cycle index"),
    (0xb278, "cycle probability"),
    (0xb2b1, "cycle length"),
    (0xaf74, "step count (RandLongBiasLow)"),
    (0xaf82, "step length"),
    (0xafba, "random effect index"),
    (0xb00a, "weight test (RandDouble)"),
    (0xb08e, "fade length, first draw"),
    (0xb09e, "fade length, second draw"),
];
/// Call sites of effect methods.
const SITE_RANDOMIZE: u32 = 0xb05a;
const SITE_FORCE_RANDOMIZE: u32 = 0xb048;
/// `CToleranceRenderStep::Render` calling `SelectEffects`: seen instead of the
/// two sites above when the effect method omits its frame pointer.
const SITE_SELECT_EFFECTS: u32 = 0xb109;
const SITE_NORMAL_RENDER: u32 = 0xb14e;

const SCHEDULER_FUNCTIONS: [&str; 3] =
    ["CToleranceEffects::Render", "CToleranceRenderStep::Render", "CToleranceRenderStep::SelectEffects"];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Symbols(Vec<(u32, String)>);

impl Symbols {
    fn load() -> Self {
        let text = std::fs::read_to_string(repo_root().join("docs/re/mpvis_symbols.tsv")).unwrap();
        let mut v: Vec<(u32, String)> = text
            .lines()
            .filter_map(|l| {
                let c: Vec<&str> = l.split('\t').collect();
                (c.get(1) == Some(&"func")).then(|| {
                    (u32::from_str_radix(c[0].trim_start_matches("0x"), 16).unwrap() - IMAGE_BASE, c[2].to_owned())
                })
            })
            .collect();
        v.sort();
        Self(v)
    }

    fn function(&self, rva: u32) -> &str {
        let i = self.0.partition_point(|(a, _)| *a <= rva);
        if i == 0 { "?" } else { &self.0[i - 1].1 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Method {
    Randomize,
    Render,
}

/// One effect invocation seen in the trace: the frame and which effect class did it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Invocation {
    frame: u32,
    class: String,
    method: Method,
}

struct Trace {
    /// Scheduler draws per frame, in order.
    scheduler: BTreeMap<u32, Vec<i32>>,
    /// Effect invocations whose class could be identified.
    invocations: BTreeSet<Invocation>,
    frames: u32,
}

fn load_trace(path: &Path, syms: &Symbols) -> Trace {
    let text = std::fs::read_to_string(path).unwrap();
    let mut seen_srand = false;
    let mut scheduler: BTreeMap<u32, Vec<i32>> = BTreeMap::new();
    let mut invocations = BTreeSet::new();
    let mut frames = 0;
    let effect_classes: Vec<&str> = REGISTRY.iter().map(|s| s.class_name).collect();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let frame: u32 = f[0].parse().unwrap();
        frames = frames.max(frame + 1);
        if f[1] == "srand" {
            seen_srand = true;
            continue;
        }
        if !seen_srand {
            continue; // constructor-time calls; srand discards their state
        }
        assert!(f.len() >= 5, "trace lacks call chains; re-capture with the current harness: {line}");
        let value: i32 = f[3].parse().unwrap();
        let mut stack = vec![u32::from_str_radix(f[2], 16).unwrap()];
        if f[4] != "-" {
            stack.extend(f[4].split(',').map(|s| u32::from_str_radix(s, 16).unwrap()));
        }
        let k = stack
            .iter()
            .position(|&r| SCHEDULER_FUNCTIONS.contains(&syms.function(r)))
            .unwrap_or_else(|| panic!("rand() outside the scheduler after srand: {line}"));
        let site = stack[k];
        if SCHEDULER_DRAW_SITES.iter().any(|&(s, _)| s == site) {
            scheduler.entry(frame).or_default().push(value);
            continue;
        }
        let method = match site {
            SITE_RANDOMIZE | SITE_FORCE_RANDOMIZE | SITE_SELECT_EFFECTS => Method::Randomize,
            SITE_NORMAL_RENDER => Method::Render,
            _ => panic!("rand() from an unknown scheduler call site {site:#x}: {line}"),
        };
        // The effect's class, if any frame between the scheduler and rand() names one.
        if let Some(class) = stack[..k]
            .iter()
            .rev()
            .filter_map(|&r| syms.function(r).split_once("::").map(|(c, _)| c))
            .find(|c| effect_classes.contains(c))
        {
            invocations.insert(Invocation { frame, class: class.to_owned(), method });
        }
    }
    Trace { scheduler, invocations, frames }
}

/// Serves recorded values, counting how many the code under test takes.
struct Scripted {
    values: Vec<i32>,
    next: usize,
}

impl Rand for Scripted {
    fn rand(&mut self) -> i32 {
        let v = *self.values.get(self.next).expect("scheduler drew more values than the original");
        self.next += 1;
        v
    }
    fn srand(&mut self, _seed: u32) {}
}

/// A placeholder effect that logs which of its methods the scheduler calls.
struct Recorder {
    inner: Placeholder,
    log: Rc<RefCell<Vec<(String, Method)>>>,
}

impl Effect for Recorder {
    fn base(&self) -> &EffectBase {
        self.inner.base()
    }
    fn base_mut(&mut self) -> &mut EffectBase {
        self.inner.base_mut()
    }
    fn randomize(&mut self, _rng: &mut dyn Rand) {
        self.log.borrow_mut().push((self.base().class_name.to_owned(), Method::Randomize));
    }
    fn mmx_render(&mut self, _rd: &mut RenderData, _rng: &mut dyn Rand) {
        self.log.borrow_mut().push((self.base().class_name.to_owned(), Method::Render));
    }
    fn normal_render(&mut self, _rd: &mut RenderData, _rng: &mut dyn Rand) {
        self.log.borrow_mut().push((self.base().class_name.to_owned(), Method::Render));
    }
}

#[test]
fn scheduler_matches_original_rand_trace() {
    let path = std::env::var_os("WMPVIS_RAND_TRACE")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_root().join("captures/rand-trace/rand.txt"));
    if !path.exists() {
        eprintln!("skipping: no trace at {} (see the test's doc comment)", path.display());
        return;
    }
    let syms = Symbols::load();
    let trace = load_trace(&path, &syms);

    let log = Rc::new(RefCell::new(Vec::new()));
    let mut effects: Vec<Box<dyn Effect>> = REGISTRY
        .iter()
        .map(|s| Box::new(Recorder { inner: Placeholder::new(s), log: log.clone() }) as Box<dyn Effect>)
        .collect();
    let mut rng = Scripted { values: trace.scheduler.values().flatten().copied().collect(), next: 0 };
    let mut rd = RenderData::new(384, 288);
    let mut schedule = Schedule::standard();

    let mut ours = BTreeSet::new();
    let mut selections = 0;
    for frame in 0..trace.frames {
        let before = rng.next;
        schedule.render(&mut effects, &mut rd, &mut rng);
        rd.size_changed = false;
        let expected = trace.scheduler.get(&frame).map_or(0, Vec::len);
        assert_eq!(
            rng.next - before,
            expected,
            "frame {frame}: scheduler drew {} values, the original {expected}",
            rng.next - before
        );
        for (class, method) in log.borrow_mut().drain(..) {
            selections += (method == Method::Randomize) as usize;
            ours.insert(Invocation { frame, class, method });
        }
    }
    assert_eq!(rng.next, rng.values.len());

    // Every effect invocation identifiable in the trace must happen in ours too.
    // (Not the reverse: invocations that use no rand() leave no trace.)
    let missing: Vec<_> = trace.invocations.difference(&ours).take(10).collect();
    assert!(missing.is_empty(), "invocations in the original but not in the port: {missing:?}");
    eprintln!(
        "{} frames, {} scheduler draws, {selections} effect selections, {} traced invocations matched",
        trace.frames,
        rng.values.len(),
        trace.invocations.len()
    );
}
