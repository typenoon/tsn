//! Where an error was raised, named by an inline cache (REPORT-v2pi §34; rt/tsn2_site.h). In a split program an operation that is
//! a call with its inline cache as an argument records the error's place itself — the address of the cache — so the check
//! after it needs no code for that. The caches of such operations are one array per function, `pics_<id>` (section tsn2_pics); the
//! function's position table (emit_c_srcpos.rs) says which location each one's operation has.
use super::*;
use crate::lir_opt::OOp;
use rustc_hash::FxHashMap;

/// the inline-cache site of `op`
fn site_of(op: &LOp) -> Option<u32> {
    match op {
        LOp::Opt(OOp::PrivGet(n, ..) | OOp::PrivSet(n, ..) | OOp::GetM(n, ..) | OOp::LoadM(n, ..) | OOp::CallM(n, ..) | OOp::CallMD(n, ..) | OOp::CallNativeS(n, ..) | OOp::StartsWithCat(Some((n, _)), ..) | OOp::DvGet { site: n, .. }) => Some(*n),
        _ => None,
    }
}

/// The function's sites with a source location: (site, location index), in the order of the array.
#[derive(Default)]
pub struct Sites {
    pub list: Vec<(u32, u32)>,
    at: FxHashMap<u32, u32>,
}

impl Sites {
    pub fn new(f: &LFunc) -> Sites {
        let mut s = Sites::default();
        let locs: FxHashMap<u32, u32> = f.locs.iter().enumerate().rev().map(|(k, l)| (l.off, k as u32)).collect();
        for i in f.blocks.iter().flat_map(|b| &b.insts) {
            if let (Some(n), Some(&k)) = (site_of(&i.op), locs.get(&i.src))
                && !s.at.contains_key(&n)
            {
                s.at.insert(n, k);
                s.list.push((n, k));
            }
        }
        s
    }

    pub fn has(&self, n: u32) -> bool {
        self.at.contains_key(&n)
    }

    /// the caches' names (the array itself is declared in front of the position table)
    pub fn names(&self, o: &mut String, f: &LFunc) {
        for (j, (n, _)) in self.list.iter().enumerate() {
            let _ = writeln!(o, "#define pic{} pics_{:016x}[{j}]", site(f, *n), f.id.0);
        }
    }

    /// Does the runtime record the place of an error `op` (as emitted; `hot`: in a loop) raises, at location `k`?
    pub fn records(&self, op: &LOp, k: u32, hot: bool, strs: &Strings) -> bool {
        let s = |k: &u32| strs.list[*k as usize].as_str();
        let n = match op {
            LOp::Opt(OOp::GetM(n, _, k)) if s(k) != "length" => n,
            LOp::Opt(OOp::LoadM(n, ..)) => n,
            LOp::Opt(OOp::CallM(n, _, k, args)) if !hot && !(args.len() == 1 && s(k) == "charCodeAt") => n,
            _ => return false,
        };
        self.at.get(n) == Some(&k)
    }
}
