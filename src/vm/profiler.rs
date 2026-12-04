use std::collections::HashMap;
use std::fmt::Write;
use std::time::Instant;

use crate::bytecode::{FunctionChunk, OpCode, OPCODE_KIND_COUNT};
use crate::std_ext::escape_json_string;
use crate::vm::jit::{analyze_jit_eligibility, JitEligibility};
use crate::vm::{ChunkRef, HeapStats, IcStats};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileFormat {
    Text,
    Json,
    Folded,
}

#[derive(Debug, Clone)]
pub struct FunctionProfile {
    pub func_id: Option<u16>,
    pub name: String,
    pub calls: u64,
    pub ops: u64,
    pub back_edges: u64,
    pub self_ns: u64,
    pub total_ns: u64,
    pub eligibility: JitEligibility,
}

#[derive(Debug, Clone)]
pub struct OpcodeProfile {
    pub name: &'static str,
    pub count: u64,
}

#[derive(Debug, Clone)]
pub struct ProfileReport {
    pub total_wall_ns: u64,
    pub total_ops: u64,
    pub optimized: bool,
    pub functions: Vec<FunctionProfile>,
    pub opcodes: Vec<OpcodeProfile>,
    pub ic_stats: IcStats,
    pub heap_stats: HeapStats,
    pub folded_stacks: Vec<(String, u64)>,
}

impl ProfileReport {
    pub fn format_text(&self) -> String {
        let mut out = String::new();
        let wall_ms = self.total_wall_ns as f64 / 1_000_000.0;
        let ops_per_sec = if self.total_wall_ns > 0 {
            (self.total_ops as f64) / (self.total_wall_ns as f64 / 1_000_000_000.0)
        } else {
            0.0
        };
        let _ = writeln!(out, "=== Crust VM Profil Raporu ===");
        let _ = writeln!(
            out,
            "Opt        : {}",
            if self.optimized { "-O1" } else { "-O0" }
        );
        let _ = writeln!(out, "Toplam Sure: {:.3} ms", wall_ms);
        let _ = writeln!(
            out,
            "Toplam Op  : {} ({:.0} op/sn)",
            self.total_ops, ops_per_sec
        );
        let _ = writeln!(out);

        let _ = writeln!(
            out,
            "{:<30} {:>8} {:>12} {:>10} {:>10} {:>10}  {}",
            "Fonksiyon", "Cagri", "Ops", "BackEdge", "Self(ms)", "Total(ms)", "JIT Adayi"
        );
        let _ = writeln!(out, "{}", "-".repeat(104));
        for f in self.functions.iter().take(25) {
            let _ = writeln!(
                out,
                "{:<30} {:>8} {:>12} {:>10} {:>10.3} {:>10.3}  {}",
                truncate_label(&f.name, 30),
                f.calls,
                f.ops,
                f.back_edges,
                f.self_ns as f64 / 1_000_000.0,
                f.total_ns as f64 / 1_000_000.0,
                f.eligibility.label()
            );
        }
        let _ = writeln!(out);

        let _ = writeln!(out, "En Sik Calisan Opcode'lar (ilk 15):");
        for op in self.opcodes.iter().take(15) {
            let pct = if self.total_ops > 0 {
                (op.count as f64) * 100.0 / (self.total_ops as f64)
            } else {
                0.0
            };
            let _ = writeln!(out, "  {:<24} {:>12} ({:>5.1}%)", op.name, op.count, pct);
        }
        let _ = writeln!(out);

        let ic_total =
            self.ic_stats.hits + self.ic_stats.misses + self.ic_stats.megamorphic_fallbacks;
        let hit_rate = if ic_total > 0 {
            (self.ic_stats.hits as f64) * 100.0 / (ic_total as f64)
        } else {
            0.0
        };
        let _ = writeln!(
            out,
            "Inline Cache : hits={}, misses={}, megamorphic={}, hit_rate={:.1}%",
            self.ic_stats.hits,
            self.ic_stats.misses,
            self.ic_stats.megamorphic_fallbacks,
            hit_rate
        );
        let _ = writeln!(
            out,
            "ARC Heap     : allocs={}, frees={}, live={}, peak={}, cycles_collected={}",
            self.heap_stats.total_allocs,
            self.heap_stats.total_frees,
            self.heap_stats.live_objects,
            self.heap_stats.peak_live_objects,
            self.heap_stats.cycles_collected
        );
        out
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("{");
        let _ = write!(
            out,
            "\"total_wall_ns\":{},\"total_ops\":{},\"optimized\":{},",
            self.total_wall_ns, self.total_ops, self.optimized
        );
        let _ = write!(
            out,
            "\"ic_stats\":{{\"hits\":{},\"misses\":{},\"megamorphic_fallbacks\":{}}},",
            self.ic_stats.hits, self.ic_stats.misses, self.ic_stats.megamorphic_fallbacks
        );
        let _ = write!(
            out,
            "\"heap_stats\":{{\"live_objects\":{},\"peak_live_objects\":{},\"total_allocs\":{},\"total_frees\":{},\"cycles_collected\":{}}},",
            self.heap_stats.live_objects,
            self.heap_stats.peak_live_objects,
            self.heap_stats.total_allocs,
            self.heap_stats.total_frees,
            self.heap_stats.cycles_collected
        );

        out.push_str("\"functions\":[");
        for (i, f) in self.functions.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let fid_str = match f.func_id {
                Some(id) => id.to_string(),
                None => "null".to_string(),
            };
            let _ = write!(out, "{{\"func_id\":{},\"name\":", fid_str);
            escape_json_string(&f.name, &mut out);
            let _ = write!(
                out,
                ",\"calls\":{},\"ops\":{},\"back_edges\":{},\"self_ns\":{},\"total_ns\":{},\"jit_eligibility\":",
                f.calls,
                f.ops,
                f.back_edges,
                f.self_ns,
                f.total_ns,
            );
            escape_json_string(f.eligibility.label(), &mut out);
            out.push('}');
        }
        out.push_str("],\"opcodes\":[");
        for (i, op) in self.opcodes.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"name\":");
            escape_json_string(op.name, &mut out);
            let _ = write!(out, ",\"count\":{}}}", op.count);
        }
        out.push_str("],\"folded_stacks\":[");
        for (i, (stack, weight)) in self.folded_stacks.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"stack\":");
            escape_json_string(stack, &mut out);
            let _ = write!(out, ",\"ops\":{}}}", weight);
        }
        out.push_str("]}");
        out
    }

    pub fn to_folded_stacks(&self) -> String {
        let mut out = String::new();
        for (stack, weight) in &self.folded_stacks {
            let _ = writeln!(out, "{} {}", stack, weight);
        }
        out
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars <= 3 {
        s.chars().take(max_chars).collect()
    } else {
        let mut t: String = s.chars().take(max_chars - 3).collect();
        t.push_str("...");
        t
    }
}

#[derive(Debug, Clone)]
struct ActiveFrameTiming {
    chunk: ChunkRef,
    entered_at: Instant,
    resumed_at: Instant,
    is_outermost: bool,
    stack_key: String,
    pending_ops: u64,
}

pub(super) struct ProfilerState {
    run_start: Instant,
    optimized: bool,
    total_ops: u64,
    opcode_counts: [u64; OPCODE_KIND_COUNT],
    func_calls: Vec<u64>,
    func_ops: Vec<u64>,
    func_back_edges: Vec<u64>,
    func_self_ns: Vec<u64>,
    func_total_ns: Vec<u64>,
    func_active_depth: Vec<u32>,
    script_calls: u64,
    script_ops: u64,
    script_back_edges: u64,
    script_self_ns: u64,
    script_total_ns: u64,
    script_active_depth: u32,
    fiber_stacks: Vec<Vec<ActiveFrameTiming>>,
    folded_ops: HashMap<String, u64>,
}

impl ProfilerState {
    pub(super) fn new(func_count: usize, optimized: bool) -> Self {
        Self {
            run_start: Instant::now(),
            optimized,
            total_ops: 0,
            opcode_counts: [0; OPCODE_KIND_COUNT],
            func_calls: vec![0; func_count],
            func_ops: vec![0; func_count],
            func_back_edges: vec![0; func_count],
            func_self_ns: vec![0; func_count],
            func_total_ns: vec![0; func_count],
            func_active_depth: vec![0; func_count],
            script_calls: 0,
            script_ops: 0,
            script_back_edges: 0,
            script_self_ns: 0,
            script_total_ns: 0,
            script_active_depth: 0,
            fiber_stacks: vec![Vec::with_capacity(16)],
            folded_ops: HashMap::new(),
        }
    }

    fn ensure_func_len(&mut self, idx: usize) {
        if self.func_calls.len() <= idx {
            let new_len = idx + 1;
            self.func_calls.resize(new_len, 0);
            self.func_ops.resize(new_len, 0);
            self.func_back_edges.resize(new_len, 0);
            self.func_self_ns.resize(new_len, 0);
            self.func_total_ns.resize(new_len, 0);
            self.func_active_depth.resize(new_len, 0);
        }
    }

    #[inline]
    pub(super) fn on_op(&mut self, fiber_id: usize, chunk_ref: ChunkRef, op: OpCode) {
        self.total_ops += 1;
        self.opcode_counts[op.kind_id()] += 1;
        match chunk_ref {
            ChunkRef::Func(fid) => {
                let idx = fid as usize;
                self.ensure_func_len(idx);
                self.func_ops[idx] += 1;
            }
            ChunkRef::Script => {
                self.script_ops += 1;
            }
        }
        if let Some(top) = self.fiber_stacks.get_mut(fiber_id).and_then(|s| s.last_mut()) {
            top.pending_ops += 1;
        }
    }

    #[inline]
    pub(super) fn on_back_edge(&mut self, chunk_ref: ChunkRef) {
        match chunk_ref {
            ChunkRef::Func(fid) => {
                let idx = fid as usize;
                self.ensure_func_len(idx);
                self.func_back_edges[idx] += 1;
            }
            ChunkRef::Script => {
                self.script_back_edges += 1;
            }
        }
    }

    fn add_self_ns(&mut self, chunk: ChunkRef, ns: u64) {
        match chunk {
            ChunkRef::Func(fid) => {
                let idx = fid as usize;
                self.ensure_func_len(idx);
                self.func_self_ns[idx] += ns;
            }
            ChunkRef::Script => {
                self.script_self_ns += ns;
            }
        }
    }

    pub(super) fn enter_frame(&mut self, fiber_id: usize, chunk_ref: ChunkRef, name: &str) {
        let now = Instant::now();
        if self.fiber_stacks.len() <= fiber_id {
            self.fiber_stacks.resize_with(fiber_id + 1, Vec::new);
        }

        let prev_top_info = if let Some(caller) = self.fiber_stacks[fiber_id].last_mut() {
            let delta = now.saturating_duration_since(caller.resumed_at).as_nanos() as u64;
            let caller_chunk = caller.chunk;
            let pending = caller.pending_ops;
            caller.pending_ops = 0;
            let mut next_key = String::with_capacity(caller.stack_key.len() + 1 + name.len());
            next_key.push_str(&caller.stack_key);
            next_key.push(';');
            next_key.push_str(name);
            let caller_key = if pending > 0 {
                Some(caller.stack_key.clone())
            } else {
                None
            };
            Some((caller_chunk, delta, caller_key, pending, next_key))
        } else {
            None
        };

        let stack_key = if let Some((caller_chunk, delta, caller_key, pending, next_key)) =
            prev_top_info
        {
            self.add_self_ns(caller_chunk, delta);
            if let Some(ck) = caller_key {
                *self.folded_ops.entry(ck).or_insert(0) += pending;
            }
            next_key
        } else {
            name.to_string()
        };

        let is_outermost = match chunk_ref {
            ChunkRef::Func(fid) => {
                let idx = fid as usize;
                self.ensure_func_len(idx);
                self.func_calls[idx] += 1;
                let outer = self.func_active_depth[idx] == 0;
                self.func_active_depth[idx] += 1;
                outer
            }
            ChunkRef::Script => {
                self.script_calls += 1;
                let outer = self.script_active_depth == 0;
                self.script_active_depth += 1;
                outer
            }
        };

        self.fiber_stacks[fiber_id].push(ActiveFrameTiming {
            chunk: chunk_ref,
            entered_at: now,
            resumed_at: now,
            is_outermost,
            stack_key,
            pending_ops: 0,
        });
    }

    pub(super) fn exit_frame(&mut self, fiber_id: usize) {
        let now = Instant::now();
        let Some(stack) = self.fiber_stacks.get_mut(fiber_id) else {
            return;
        };
        let Some(top) = stack.pop() else {
            return;
        };
        if let Some(caller) = stack.last_mut() {
            caller.resumed_at = now;
        }

        let self_delta = now.saturating_duration_since(top.resumed_at).as_nanos() as u64;
        let total_delta = if top.is_outermost {
            now.saturating_duration_since(top.entered_at).as_nanos() as u64
        } else {
            0
        };

        match top.chunk {
            ChunkRef::Func(fid) => {
                let idx = fid as usize;
                self.ensure_func_len(idx);
                self.func_self_ns[idx] += self_delta;
                if top.is_outermost {
                    self.func_total_ns[idx] += total_delta;
                }
                self.func_active_depth[idx] = self.func_active_depth[idx].saturating_sub(1);
            }
            ChunkRef::Script => {
                self.script_self_ns += self_delta;
                if top.is_outermost {
                    self.script_total_ns += total_delta;
                }
                self.script_active_depth = self.script_active_depth.saturating_sub(1);
            }
        }

        if top.pending_ops > 0 {
            *self.folded_ops.entry(top.stack_key).or_insert(0) += top.pending_ops;
        }
    }

    pub(super) fn on_fiber_switch(&mut self, old_fiber: usize, new_fiber: usize) {
        if old_fiber == new_fiber {
            return;
        }
        let now = Instant::now();
        let old_flush = self
            .fiber_stacks
            .get_mut(old_fiber)
            .and_then(|s| s.last_mut())
            .map(|top| {
                let delta = now.saturating_duration_since(top.resumed_at).as_nanos() as u64;
                top.resumed_at = now;
                (top.chunk, delta)
            });
        if let Some((chunk, delta)) = old_flush {
            self.add_self_ns(chunk, delta);
        }
        if let Some(new_top) = self
            .fiber_stacks
            .get_mut(new_fiber)
            .and_then(|s| s.last_mut())
        {
            new_top.resumed_at = now;
        }
    }

    pub(super) fn finalize(
        mut self,
        functions: &[FunctionChunk],
        script: Option<&FunctionChunk>,
        ic_stats: IcStats,
        heap_stats: HeapStats,
    ) -> ProfileReport {
        for fid in 0..self.fiber_stacks.len() {
            while !self.fiber_stacks[fid].is_empty() {
                self.exit_frame(fid);
            }
        }

        let total_wall_ns = self.run_start.elapsed().as_nanos() as u64;

        let mut fn_profiles = Vec::new();
        if self.script_calls > 0 || self.script_ops > 0 {
            fn_profiles.push(FunctionProfile {
                func_id: None,
                name: "$script".to_string(),
                calls: self.script_calls,
                ops: self.script_ops,
                back_edges: self.script_back_edges,
                self_ns: self.script_self_ns,
                total_ns: self.script_total_ns.max(self.script_self_ns),
                eligibility: script
                    .map(analyze_jit_eligibility)
                    .unwrap_or(JitEligibility::NumericLeaf),
            });
        }

        for (idx, chunk) in functions.iter().enumerate() {
            let calls = self.func_calls.get(idx).copied().unwrap_or(0);
            let ops = self.func_ops.get(idx).copied().unwrap_or(0);
            if calls == 0 && ops == 0 {
                continue;
            }
            let self_ns = self.func_self_ns.get(idx).copied().unwrap_or(0);
            let total_ns = self.func_total_ns.get(idx).copied().unwrap_or(0);
            fn_profiles.push(FunctionProfile {
                func_id: Some(idx as u16),
                name: chunk.name.clone(),
                calls,
                ops,
                back_edges: self.func_back_edges.get(idx).copied().unwrap_or(0),
                self_ns,
                total_ns: total_ns.max(self_ns),
                eligibility: analyze_jit_eligibility(chunk),
            });
        }
        fn_profiles.sort_by(|a, b| {
            b.self_ns
                .cmp(&a.self_ns)
                .then_with(|| b.ops.cmp(&a.ops))
                .then_with(|| b.calls.cmp(&a.calls))
                .then_with(|| a.name.cmp(&b.name))
        });

        let mut op_profiles = Vec::new();
        for (id, &count) in self.opcode_counts.iter().enumerate() {
            if count > 0 {
                op_profiles.push(OpcodeProfile {
                    name: OpCode::kind_name(id),
                    count,
                });
            }
        }
        op_profiles.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(b.name)));

        let mut folded_stacks: Vec<(String, u64)> = self
            .folded_ops
            .into_iter()
            .filter(|(_, w)| *w > 0)
            .collect();
        folded_stacks.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        ProfileReport {
            total_wall_ns,
            total_ops: self.total_ops,
            optimized: self.optimized,
            functions: fn_profiles,
            opcodes: op_profiles,
            ic_stats,
            heap_stats,
            folded_stacks,
        }
    }
}
