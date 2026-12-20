//! Processes tab: sortable / filterable table, tree view, actions and detail windows.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use egui::{Align, Color32, Key, Layout, Modifiers, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};

use crate::app::TaskApp;
use crate::sys::actions::{self, Action, Outcome, Sig};
use crate::sys::details::{self, ProcDetails};
use crate::sys::{ProcInfo, Snapshot};
use crate::ui::icons::Icons;
use crate::ui::{fmt, t, theme};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Col {
    Name,
    Pid,
    User,
    Cpu,
    Mem,
    Read,
    Write,
    Gpu,
    GpuMem,
    Threads,
    Nice,
    State,
    Started,
    Command,
}

const ALL_COLS: [Col; 14] = [
    Col::Name,
    Col::Pid,
    Col::User,
    Col::Cpu,
    Col::Mem,
    Col::Read,
    Col::Write,
    Col::Gpu,
    Col::GpuMem,
    Col::Threads,
    Col::Nice,
    Col::State,
    Col::Started,
    Col::Command,
];

impl Col {
    fn title(self) -> &'static str {
        match self {
            Col::Name => "Name",
            Col::Pid => "PID",
            Col::User => "User",
            Col::Cpu => "CPU",
            Col::Mem => "Memory",
            Col::Read => "Disk read",
            Col::Write => "Disk write",
            Col::Gpu => "GPU",
            Col::GpuMem => "GPU memory",
            Col::Threads => "Threads",
            Col::Nice => "Nice",
            Col::State => "Status",
            Col::Started => "Started",
            Col::Command => "Command line",
        }
    }

    fn numeric(self) -> bool {
        matches!(
            self,
            Col::Pid | Col::Cpu | Col::Mem | Col::Read | Col::Write | Col::Gpu | Col::GpuMem | Col::Threads | Col::Nice
        )
    }

    fn width(self) -> f32 {
        match self {
            Col::Name => 230.0,
            Col::Pid => 70.0,
            Col::User => 95.0,
            Col::Cpu => 70.0,
            Col::Mem => 95.0,
            Col::Read | Col::Write => 95.0,
            Col::Gpu => 70.0,
            Col::GpuMem => 95.0,
            Col::Threads => 70.0,
            Col::Nice => 50.0,
            Col::State => 90.0,
            Col::Started => 150.0,
            Col::Command => 300.0,
        }
    }
}

struct DetailsWin {
    pid: i32,
    name: String,
    data: ProcDetails,
    read_at: Instant,
    open: bool,
    tab: u8,
}

pub struct ProcessesState {
    pub filter: String,
    sort: Col,
    asc: bool,
    tree: bool,
    only_mine: bool,
    show_kernel: bool,
    pub selected: HashSet<i32>,
    anchor: Option<i32>,
    collapsed: HashSet<i32>,
    cols: Vec<Col>,
    confirm: Option<Action>,
    skip_confirm: bool,
    elevate: Option<Action>,
    custom_nice: Option<(Vec<i32>, i32)>,
    windows: Vec<DetailsWin>,
    focus_search: bool,
    scroll_to: Option<usize>,
}

impl Default for ProcessesState {
    fn default() -> Self {
        ProcessesState {
            filter: String::new(),
            sort: Col::Cpu,
            asc: false,
            tree: false,
            only_mine: false,
            show_kernel: false,
            selected: HashSet::new(),
            anchor: None,
            collapsed: HashSet::new(),
            cols: ALL_COLS.iter().copied().filter(|c| *c != Col::Started).collect(),
            confirm: None,
            skip_confirm: false,
            elevate: None,
            custom_nice: None,
            windows: Vec::new(),
            focus_search: false,
            scroll_to: None,
        }
    }
}

struct Row {
    idx: usize,
    depth: usize,
    has_children: bool,
}

enum Intent {
    Click(i32, Modifiers),
    RightClick(i32),
    Open(i32),
    Act(Action),
    Toggle(i32),
    Sort(Col),
    CustomNice(Vec<i32>),
    Copy(String),
    OpenFolder(i32),
}

impl ProcessesState {
    pub fn settings(&self) -> Vec<(&'static str, String)> {
        let cols: Vec<String> = self.cols.iter().map(|c| format!("{c:?}")).collect();
        vec![
            ("sort", format!("{:?}", self.sort)),
            ("asc", self.asc.to_string()),
            ("tree", self.tree.to_string()),
            ("only_mine", self.only_mine.to_string()),
            ("show_kernel", self.show_kernel.to_string()),
            ("columns", cols.join(",")),
        ]
    }

    pub fn load_setting(&mut self, k: &str, v: &str) {
        let col = |name: &str| ALL_COLS.iter().copied().find(|c| format!("{c:?}") == name);
        match k {
            "sort" => {
                if let Some(c) = col(v) {
                    self.sort = c;
                }
            }
            "asc" => self.asc = v == "true",
            "tree" => self.tree = v == "true",
            "only_mine" => self.only_mine = v == "true",
            "show_kernel" => self.show_kernel = v == "true",
            "columns" => {
                let mut cols: Vec<Col> = v.split(',').filter_map(col).collect();
                if !cols.contains(&Col::Name) {
                    cols.insert(0, Col::Name);
                }
                cols.sort_by_key(|x| ALL_COLS.iter().position(|y| y == x));
                cols.dedup();
                self.cols = cols;
            }
            _ => {}
        }
    }

    pub fn on_snapshot(&mut self, snap: &Snapshot) {
        let alive: HashSet<i32> = snap.procs.iter().map(|p| p.pid).collect();
        self.selected.retain(|p| alive.contains(p));
        self.collapsed.retain(|p| alive.contains(p));
    }

    fn cmp(&self, a: &ProcInfo, b: &ProcInfo) -> Ordering {
        let o = match self.sort {
            Col::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            Col::Pid => a.pid.cmp(&b.pid),
            Col::User => a.user.cmp(&b.user),
            Col::Cpu => a.cpu.total_cmp(&b.cpu),
            Col::Mem => a.mem.cmp(&b.mem),
            Col::Read => a.read_rate.unwrap_or(-1.0).total_cmp(&b.read_rate.unwrap_or(-1.0)),
            Col::Write => a.write_rate.unwrap_or(-1.0).total_cmp(&b.write_rate.unwrap_or(-1.0)),
            Col::Gpu => a.gpu.unwrap_or(-1.0).total_cmp(&b.gpu.unwrap_or(-1.0)),
            Col::GpuMem => a.gpu_mem.unwrap_or(0).cmp(&b.gpu_mem.unwrap_or(0)),
            Col::Threads => a.threads.cmp(&b.threads),
            Col::Nice => a.nice.cmp(&b.nice),
            Col::State => a.state.cmp(&b.state),
            Col::Started => a.start_time.total_cmp(&b.start_time),
            Col::Command => a.cmdline.cmp(&b.cmdline),
        };
        let o = if self.asc { o } else { o.reverse() };
        o.then(a.pid.cmp(&b.pid))
    }

    fn build_rows(&self, procs: &[ProcInfo], my_uid: u32) -> Vec<Row> {
        let q = self.filter.trim().to_lowercase();
        let base: Vec<usize> = (0..procs.len())
            .filter(|&i| {
                let p = &procs[i];
                (self.show_kernel || !p.kernel_thread) && (!self.only_mine || p.uid == my_uid)
            })
            .collect();
        let matches = |p: &ProcInfo| {
            q.is_empty()
                || p.name.to_lowercase().contains(&q)
                || p.user.to_lowercase().contains(&q)
                || p.pid.to_string().starts_with(&q)
                || p.cmdline.to_lowercase().contains(&q)
        };

        if !self.tree {
            let mut rows: Vec<usize> = base.into_iter().filter(|&i| matches(&procs[i])).collect();
            rows.sort_by(|&a, &b| self.cmp(&procs[a], &procs[b]));
            return rows
                .into_iter()
                .map(|idx| Row {
                    idx,
                    depth: 0,
                    has_children: false,
                })
                .collect();
        }

        // Tree: matching processes plus all their ancestors.
        let by_pid: HashMap<i32, usize> = base.iter().map(|&i| (procs[i].pid, i)).collect();
        let mut visible: HashSet<i32> = HashSet::new();
        for &i in &base {
            if matches(&procs[i]) {
                let mut pid = procs[i].pid;
                while visible.insert(pid) {
                    match by_pid.get(&pid).map(|&j| procs[j].ppid) {
                        Some(pp) if by_pid.contains_key(&pp) => pid = pp,
                        _ => break,
                    }
                }
            }
        }
        let mut children: HashMap<i32, Vec<usize>> = HashMap::new();
        let mut roots = Vec::new();
        for &i in &base {
            let p = &procs[i];
            if !visible.contains(&p.pid) {
                continue;
            }
            if visible.contains(&p.ppid) && p.ppid != p.pid {
                children.entry(p.ppid).or_default().push(i);
            } else {
                roots.push(i);
            }
        }
        let sort = |v: &mut Vec<usize>| v.sort_by(|&a, &b| self.cmp(&procs[a], &procs[b]));
        sort(&mut roots);
        for v in children.values_mut() {
            sort(v);
        }
        let mut rows = Vec::new();
        let mut stack: Vec<(usize, usize)> = roots.into_iter().rev().map(|i| (i, 0)).collect();
        while let Some((i, depth)) = stack.pop() {
            let pid = procs[i].pid;
            let kids = children.get(&pid);
            rows.push(Row {
                idx: i,
                depth,
                has_children: kids.is_some(),
            });
            if let Some(kids) = kids
                && !self.collapsed.contains(&pid)
            {
                stack.extend(kids.iter().rev().map(|&k| (k, depth + 1)));
            }
        }
        rows
    }
}

impl TaskApp {
    pub fn processes_ui(&mut self, ui: &mut Ui) {
        let mut intents = Vec::new();
        self.processes_toolbar(ui, &mut intents);
        ui.add_space(4.0);

        let rows = self.procs.build_rows(&self.snap.procs, self.mon.info.my_uid);
        self.process_keys(ui, &rows, &mut intents);
        self.process_table(ui, &rows, &mut intents);
        self.apply_intents(intents, &rows);
        self.process_modals(ui.ctx());
    }

    fn processes_toolbar(&mut self, ui: &mut Ui, intents: &mut Vec<Intent>) {
        ui.horizontal(|ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.procs.filter)
                    .hint_text("🔍 Filter by name, PID, user or command  (Ctrl+F)")
                    .desired_width(340.0),
            );
            if self.procs.focus_search {
                search.request_focus();
                self.procs.focus_search = false;
            }
            if !self.procs.filter.is_empty() && ui.small_button("✖").clicked() {
                self.procs.filter.clear();
            }
            ui.separator();
            ui.toggle_value(&mut self.procs.tree, RichText::new("🌲 Tree").color(t().ok))
                .on_hover_text("Group processes under their parent");
            ui.checkbox(
                &mut self.procs.only_mine,
                RichText::new("👤 My processes").color(t().info),
            );
            ui.checkbox(
                &mut self.procs.show_kernel,
                RichText::new("🐧 Kernel threads").color(t().warn),
            );
            ui.menu_button(RichText::new("☰ Columns ⏷").color(t().tabs[1]), |ui| {
                for c in ALL_COLS.iter().skip(1) {
                    let mut on = self.procs.cols.contains(c);
                    if ui.checkbox(&mut on, c.title()).changed() {
                        if on {
                            self.procs.cols.push(*c);
                            self.procs.cols.sort_by_key(|x| ALL_COLS.iter().position(|y| y == x));
                        } else {
                            self.procs.cols.retain(|x| x != c);
                        }
                    }
                }
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let sel: Vec<i32> = self.procs.selected.iter().copied().collect();
                let has = !sel.is_empty();
                if ui
                    .add_enabled(
                        has,
                        if has {
                            egui::Button::new(RichText::new("✖ End task").strong().color(theme::on_accent()))
                                .fill(t().bad)
                        } else {
                            egui::Button::new(RichText::new("✖ End task").color(t().weak))
                        },
                    )
                    .on_hover_text("Send SIGTERM (Del). Shift+Del sends SIGKILL")
                    .clicked()
                {
                    intents.push(Intent::Act(Action::Signal(sel.clone(), Sig::Term)));
                }
                ui.add_enabled_ui(has, |ui| {
                    ui.menu_button("More ⏷", |ui| action_menu(ui, &sel, &self.snap.procs, intents));
                });
                if has {
                    ui.label(RichText::new(format!("{} selected", sel.len())).weak());
                }
            });
        });
    }

    fn process_keys(&mut self, ui: &Ui, rows: &[Row], intents: &mut Vec<Intent>) {
        let ctx = ui.ctx();
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.procs.focus_search = true;
        }
        if ctx.egui_wants_keyboard_input() || self.procs.confirm.is_some() || self.procs.elevate.is_some() {
            return;
        }
        let sel: Vec<i32> = self.procs.selected.iter().copied().collect();
        let (del, shift_del, enter, up, down, esc) = ctx.input(|i| {
            (
                i.key_pressed(Key::Delete) && !i.modifiers.shift,
                i.key_pressed(Key::Delete) && i.modifiers.shift,
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::Escape),
            )
        });
        if !sel.is_empty() {
            if del {
                intents.push(Intent::Act(Action::Signal(sel.clone(), Sig::Term)));
            }
            if shift_del {
                intents.push(Intent::Act(Action::Signal(sel.clone(), Sig::Kill)));
            }
            if enter {
                for pid in &sel {
                    intents.push(Intent::Open(*pid));
                }
            }
        }
        if esc {
            self.procs.selected.clear();
        }
        if (up || down) && !rows.is_empty() {
            let pos = self
                .procs
                .anchor
                .and_then(|a| rows.iter().position(|r| self.snap.procs[r.idx].pid == a));
            let next = match pos {
                None => 0,
                Some(p) if up => p.saturating_sub(1),
                Some(p) => (p + 1).min(rows.len() - 1),
            };
            let pid = self.snap.procs[rows[next].idx].pid;
            self.procs.selected = HashSet::from([pid]);
            self.procs.anchor = Some(pid);
            self.procs.scroll_to = Some(next);
        }
    }

    fn process_table(&mut self, ui: &mut Ui, rows: &[Row], intents: &mut Vec<Intent>) {
        let st = &self.procs;
        let snap = &self.snap;
        let cols = st.cols.clone();
        let total_mem = snap.mem.total.max(1) as f32;
        let total_read: f64 = snap.procs.iter().filter_map(|p| p.read_rate).sum();
        let total_write: f64 = snap.procs.iter().filter_map(|p| p.write_rate).sum();
        // Busiest GPU, like the CPU total above the CPU column.
        let gpu_total = snap.gpus.iter().filter_map(|g| g.util).reduce(f32::max);
        let gpu_mem_total = snap.gpus.iter().filter_map(|g| g.mem_used).reduce(|a, b| a + b);
        let icons = &mut self.icons;
        let row_h = 22.0;

        let mut table = TableBuilder::new(ui)
            .id_salt(("procs", cols.len()))
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .min_scrolled_height(0.0);
        if let Some(r) = st.scroll_to {
            table = table.scroll_to_row(r, None);
        }
        let last = cols.len() - 1;
        for (i, c) in cols.iter().enumerate() {
            let col = if i == last {
                Column::remainder().at_least(60.0).clip(true)
            } else {
                Column::initial(c.width()).at_least(36.0).clip(true)
            };
            table = table.column(col);
        }

        table
            .header(38.0, |mut header| {
                for (i, c) in cols.iter().enumerate() {
                    header.col(|ui| {
                        let th = t();
                        let mem_pct = snap.mem.used as f32 / total_mem;
                        let (total, color) = match c {
                            Col::Cpu => (
                                Some(format!("{:.0}%", snap.cpu_total)),
                                theme::heat(snap.cpu_total / 100.0),
                            ),
                            Col::Mem => (Some(format!("{:.0}%", mem_pct * 100.0)), th.mem),
                            Col::Read => (Some(fmt::rate(total_read)), th.disk),
                            Col::Write => (Some(fmt::rate(total_write)), th.disk_w),
                            Col::Gpu => (
                                gpu_total.map(|g| format!("{g:.0}%")),
                                theme::mix(th.gpu, theme::heat(gpu_total.unwrap_or(0.0) / 100.0), 0.3),
                            ),
                            Col::GpuMem => (gpu_mem_total.map(fmt::bytes), th.gpu),
                            _ => (None, th.text),
                        };
                        let sorted = st.sort == *c;
                        let arrow = if st.sort == *c {
                            if st.asc { " ⏶" } else { " ⏷" }
                        } else {
                            ""
                        };
                        let layout = if c.numeric() {
                            Layout::top_down(Align::Max)
                        } else {
                            Layout::top_down(Align::Min)
                        };
                        let rect = ui.max_rect();
                        ui.with_layout(layout, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(
                                RichText::new(total.unwrap_or_default())
                                    .size(15.5)
                                    .strong()
                                    .color(color),
                            );
                            let title = RichText::new(format!("{}{arrow}", c.title())).small();
                            ui.label(if sorted {
                                title.color(th.tabs[1]).strong()
                            } else {
                                title.color(th.weak)
                            });
                        });
                        let r = ui.interact(rect, ui.scope_id().with(("hdr", i)), Sense::click());
                        if r.clicked() {
                            intents.push(Intent::Sort(*c));
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(row_h, rows.len(), |mut row| {
                    let r = &rows[row.index()];
                    let p = &snap.procs[r.idx];
                    row.set_selected(st.selected.contains(&p.pid));
                    for c in &cols {
                        row.col(|ui| cell(ui, *c, p, r, st, total_mem, icons, intents));
                    }
                    let resp = row.response();
                    if resp.double_clicked() {
                        intents.push(Intent::Open(p.pid));
                    } else if resp.clicked() {
                        let m = ui_modifiers(&resp);
                        intents.push(Intent::Click(p.pid, m));
                    }
                    if resp.secondary_clicked() {
                        intents.push(Intent::RightClick(p.pid));
                    }
                    resp.context_menu(|ui| {
                        let targets: Vec<i32> = if st.selected.contains(&p.pid) {
                            st.selected.iter().copied().collect()
                        } else {
                            vec![p.pid]
                        };
                        ui.label(
                            RichText::new(if targets.len() == 1 {
                                format!("{} ({})", p.name, p.pid)
                            } else {
                                format!("{} processes", targets.len())
                            })
                            .strong(),
                        );
                        ui.separator();
                        action_menu(ui, &targets, &snap.procs, intents);
                    });
                });
            });
        self.procs.scroll_to = None;
    }

    fn apply_intents(&mut self, intents: Vec<Intent>, rows: &[Row]) {
        for intent in intents {
            match intent {
                Intent::Click(pid, m) => {
                    let st = &mut self.procs;
                    if m.command {
                        if !st.selected.remove(&pid) {
                            st.selected.insert(pid);
                        }
                        st.anchor = Some(pid);
                    } else if m.shift && st.anchor.is_some() {
                        let pos = |x: i32| rows.iter().position(|r| self.snap.procs[r.idx].pid == x);
                        if let (Some(a), Some(b)) = (pos(st.anchor.unwrap()), pos(pid)) {
                            let (lo, hi) = (a.min(b), a.max(b));
                            st.selected = rows[lo..=hi].iter().map(|r| self.snap.procs[r.idx].pid).collect();
                        }
                    } else {
                        st.selected = HashSet::from([pid]);
                        st.anchor = Some(pid);
                    }
                }
                Intent::RightClick(pid) => {
                    if !self.procs.selected.contains(&pid) {
                        self.procs.selected = HashSet::from([pid]);
                        self.procs.anchor = Some(pid);
                    }
                }
                Intent::Open(pid) => self.open_details(pid),
                Intent::Act(a) => self.request_action(a),
                Intent::Toggle(pid) => {
                    if !self.procs.collapsed.remove(&pid) {
                        self.procs.collapsed.insert(pid);
                    }
                }
                Intent::Sort(c) => {
                    if self.procs.sort == c {
                        self.procs.asc = !self.procs.asc;
                    } else {
                        self.procs.sort = c;
                        self.procs.asc = !c.numeric() || c == Col::Pid || c == Col::Nice;
                    }
                }
                Intent::CustomNice(pids) => {
                    let cur = self
                        .snap
                        .procs
                        .iter()
                        .find(|p| Some(&p.pid) == pids.first())
                        .map(|p| p.nice)
                        .unwrap_or(0);
                    self.procs.custom_nice = Some((pids, cur));
                }
                Intent::Copy(text) => {
                    self.ctx.copy_text(text);
                    self.notify("Copied to clipboard", false);
                }
                Intent::OpenFolder(pid) => match std::fs::read_link(format!("/proc/{pid}/exe")) {
                    Ok(exe) => {
                        let dir = exe.parent().map(|d| d.to_path_buf()).unwrap_or(exe);
                        if let Err(e) = std::process::Command::new("xdg-open").arg(&dir).spawn() {
                            self.notify(format!("xdg-open failed: {e}"), true);
                        }
                    }
                    Err(e) => self.notify(format!("Cannot read executable path: {e}"), true),
                },
            }
        }
    }

    pub fn request_action(&mut self, a: Action) {
        let destructive = matches!(a, Action::Signal(_, Sig::Term | Sig::Kill | Sig::Stop));
        if destructive && !self.procs.skip_confirm {
            self.procs.confirm = Some(a);
        } else {
            self.run_action(a);
        }
    }

    fn run_action(&mut self, a: Action) {
        match actions::apply(&a) {
            Outcome::Ok => {
                self.notify(format!("{} — done", a.describe()), false);
                self.refresh_now();
            }
            Outcome::PermissionDenied => self.procs.elevate = Some(a),
            Outcome::Err(e) => self.notify(format!("{}: {e}", a.describe()), true),
        }
    }

    fn process_modals(&mut self, ctx: &egui::Context) {
        if let Some(a) = self.procs.confirm.clone() {
            let mut close = false;
            let mut run = false;
            let names = target_names(&a, &self.snap.procs);
            let m = egui::Modal::new(egui::Id::unique("confirm_action")).show(ctx, |ui| {
                ui.set_width(420.0);
                let (title, warn) = match &a {
                    Action::Signal(_, Sig::Kill) => (
                        "Kill process?",
                        "Killing a process stops it immediately; unsaved data will be lost.",
                    ),
                    Action::Signal(_, Sig::Stop) => {
                        ("Suspend process?", "The process will freeze until you resume it.")
                    }
                    _ => (
                        "End process?",
                        "The process is asked to quit. Unsaved data may be lost.",
                    ),
                };
                ui.heading(title);
                ui.add_space(6.0);
                ui.label(names);
                ui.add_space(4.0);
                ui.label(RichText::new(warn).weak());
                ui.add_space(8.0);
                ui.checkbox(&mut self.procs.skip_confirm, "Don't ask again this session");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let verb = match &a {
                        Action::Signal(_, s) => s.verb(),
                        _ => "OK",
                    };
                    if ui.button(RichText::new(verb).strong().color(t().bad)).clicked() {
                        run = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    run = true;
                }
            });
            if m.should_close() {
                close = true;
            }
            if run {
                self.procs.confirm = None;
                self.run_action(a);
            } else if close {
                self.procs.confirm = None;
                self.procs.skip_confirm = false;
            }
        }

        if let Some(a) = self.procs.elevate.clone() {
            let mut close = false;
            let mut go = false;
            let m = egui::Modal::new(egui::Id::unique("elevate")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading("Permission denied");
                ui.add_space(6.0);
                ui.label(format!("{} requires administrator rights.", a.describe()));
                ui.label(RichText::new("Retry through pkexec (you will be asked for your password).").weak());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("🔒 Retry as administrator").strong()).clicked() {
                        go = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if m.should_close() {
                close = true;
            }
            if go || close {
                self.procs.elevate = None;
            }
            if go {
                let desc = a.describe();
                self.spawn(
                    move || actions::apply_elevated(&a),
                    move |app, r| {
                        match r {
                            Ok(()) => app.notify(format!("{desc} — done"), false),
                            Err(e) => app.notify(format!("{desc}: {e}"), true),
                        }
                        app.refresh_now();
                    },
                );
            }
        }

        if let Some((pids, mut nice)) = self.procs.custom_nice.clone() {
            let mut close = false;
            let mut apply = false;
            let m = egui::Modal::new(egui::Id::unique("custom_nice")).show(ctx, |ui| {
                ui.set_width(360.0);
                ui.heading("Change priority");
                ui.add_space(6.0);
                ui.add(egui::Slider::new(&mut nice, -20..=19).text("nice"));
                ui.label(
                    RichText::new(
                        "Lower value = higher priority. Values below the current one need administrator rights.",
                    )
                    .weak(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Change").strong()).clicked() {
                        apply = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if m.should_close() {
                close = true;
            }
            if apply {
                self.procs.custom_nice = None;
                self.request_action(Action::Nice(pids, nice));
            } else if close {
                self.procs.custom_nice = None;
            } else {
                self.procs.custom_nice = Some((pids, nice));
            }
        }
    }

    fn open_details(&mut self, pid: i32) {
        if let Some(w) = self.procs.windows.iter_mut().find(|w| w.pid == pid) {
            w.open = true;
            return;
        }
        let name = self
            .snap
            .procs
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let info = &self.mon.info;
        self.procs.windows.push(DetailsWin {
            pid,
            name,
            data: details::read(pid, info.boot_time, info.clk_tck),
            read_at: Instant::now(),
            open: true,
            tab: 0,
        });
    }

    /// Detail windows float above every tab.
    pub fn process_windows(&mut self, ctx: &egui::Context) {
        let mut intents = Vec::new();
        let (boot, tck) = (self.mon.info.boot_time, self.mon.info.clk_tck);
        let snap = &self.snap;
        for w in &mut self.procs.windows {
            if w.read_at.elapsed() > Duration::from_secs(2) && w.data.alive {
                w.data = details::read(w.pid, boot, tck);
                w.read_at = Instant::now();
            }
            let live = snap.procs.iter().find(|p| p.pid == w.pid);
            let title = format!("{} ({})", w.name, w.pid);
            egui::Window::new(title)
                .id(egui::Id::unique(("details", w.pid)))
                .open(&mut w.open)
                .default_size([560.0, 460.0])
                .resizable(true)
                .show(ctx, |ui| {
                    details_body(ui, w.pid, &mut w.tab, &w.data, live, &mut intents)
                });
            ctx.request_repaint_after(Duration::from_secs(2));
        }
        self.procs.windows.retain(|w| w.open);
        let rows: Vec<Row> = Vec::new();
        self.apply_intents(intents, &rows);
    }
}

fn ui_modifiers(resp: &egui::Response) -> Modifiers {
    resp.ctx.input(|i| i.modifiers)
}

#[allow(clippy::too_many_arguments)]
fn cell(
    ui: &mut Ui,
    c: Col,
    p: &ProcInfo,
    r: &Row,
    st: &ProcessesState,
    total_mem: f32,
    icons: &mut Icons,
    intents: &mut Vec<Intent>,
) {
    let th = t();
    // Right-aligned figure over a gradient bar; the text picks up the bar colour once it matters.
    let right = |ui: &mut Ui, text: String, frac: f32, color: Option<Color32>| {
        let mut rt = RichText::new(text);
        if let Some(col) = color
            && frac > 0.02
        {
            theme::cell_bar(ui, frac, col);
            rt = rt.color(if th.dark {
                theme::mix(col, Color32::WHITE, 0.35)
            } else {
                theme::mix(col, Color32::BLACK, 0.3)
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(6.0);
            ui.label(rt);
        });
    };
    // Bars use a square-root scale so a few percent is already visible.
    let io = |v: Option<f64>| match v {
        None => ("—".to_string(), 0.0),
        Some(x) if x < 1.0 => ("0 B/s".to_string(), 0.0),
        Some(x) => (fmt::rate(x), ((x / (64.0 * 1024.0 * 1024.0)) as f32).sqrt()),
    };
    match c {
        Col::Name => {
            if st.tree {
                ui.add_space(r.depth as f32 * 14.0);
                if r.has_children {
                    let icon = if st.collapsed.contains(&p.pid) { "⏵" } else { "⏷" };
                    let level = th.rainbow[r.depth % th.rainbow.len()];
                    if ui
                        .add(egui::Button::new(RichText::new(icon).color(level)).frame(false).small())
                        .clicked()
                    {
                        intents.push(Intent::Toggle(p.pid));
                    }
                } else {
                    ui.add_space(18.0);
                }
            }
            let app = icons.for_proc(p).cloned();
            icons.show(
                ui,
                app.as_ref().and_then(|a| a.icon.as_deref()),
                theme::hash_color(&p.name),
                16.0,
            );
            let mut text = RichText::new(&p.name);
            if p.state == 'Z' || p.state == 'T' {
                text = text.italics().color(th.weak);
            }
            let cmd = if p.cmdline.is_empty() { &p.name } else { &p.cmdline };
            let hover = match app.as_ref().filter(|a| !a.name.is_empty()) {
                Some(a) => format!("{}\n{cmd}", a.name),
                None => cmd.clone(),
            };
            ui.add(egui::Label::new(text).truncate()).on_hover_text(hover);
        }
        Col::Pid => {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.0);
                ui.label(RichText::new(p.pid.to_string()).color(theme::mix(th.weak, th.info, 0.5)));
            });
        }
        Col::User => {
            let color = if p.uid == 0 { th.bad } else { theme::hash_color(&p.user) };
            ui.add(egui::Label::new(RichText::new(&p.user).color(color)).truncate());
        }
        Col::Cpu => {
            let frac = (p.cpu / 100.0).sqrt();
            right(ui, format!("{:.1}%", p.cpu), frac, Some(theme::heat(frac)))
        }
        Col::Mem => right(ui, fmt::bytes(p.mem), (p.mem as f32 / total_mem).sqrt(), Some(th.mem)),
        Col::Read => {
            let (text, h) = io(p.read_rate);
            right(ui, text, h, Some(th.disk))
        }
        Col::Write => {
            let (text, h) = io(p.write_rate);
            right(ui, text, h, Some(th.disk_w))
        }
        Col::Gpu => match p.gpu {
            Some(g) => {
                let frac = (g / 100.0).sqrt();
                let resp = ui
                    .scope(|ui| right(ui, format!("{g:.1}%"), frac, Some(th.gpu)))
                    .response;
                if let Some(e) = &p.gpu_engine {
                    resp.on_hover_text(e);
                }
            }
            None => right(ui, "—".into(), 0.0, None),
        },
        Col::GpuMem => match p.gpu_mem {
            Some(b) => right(ui, fmt::bytes(b), (b as f32 / (8u64 << 30) as f32).sqrt(), Some(th.gpu)),
            None => right(ui, "—".into(), 0.0, None),
        },
        Col::Threads => {
            let color = if p.threads >= 100 { Some(th.warn) } else { None };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.0);
                let mut rt = RichText::new(p.threads.to_string());
                if let Some(c) = color {
                    rt = rt.color(c);
                }
                ui.label(rt);
            });
        }
        Col::Nice => {
            let color = match p.nice {
                n if n < 0 => th.bad,
                n if n > 0 => th.info,
                _ => th.weak,
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.0);
                ui.label(RichText::new(p.nice.to_string()).color(color));
            });
        }
        Col::State => {
            let color = match p.state {
                'R' => th.ok,
                'D' => th.warn,
                'Z' | 'T' => th.bad,
                'I' => th.weak,
                _ => th.info,
            };
            theme::pill(ui, fmt::state_name(p.state), color);
        }
        Col::Started => {
            // start_time is seconds since boot; the detail window shows wall-clock time.
            ui.label(RichText::new(fmt::duration(p.start_time)).color(th.rainbow[5]))
                .on_hover_text("Time after boot");
        }
        Col::Command => {
            ui.add(egui::Label::new(RichText::new(&p.cmdline).color(th.weak)).truncate());
        }
    }
}

fn action_menu(ui: &mut Ui, pids: &[i32], procs: &[ProcInfo], intents: &mut Vec<Intent>) {
    let v = pids.to_vec();
    let mut act = |ui: &mut Ui, label: &str, hint: &str, a: Action| {
        if ui.add(egui::Button::new(label).shortcut_text(hint)).clicked() {
            intents.push(Intent::Act(a));
            ui.close();
        }
    };
    act(ui, "End task", "Del", Action::Signal(v.clone(), Sig::Term));
    act(ui, "Kill", "Shift+Del", Action::Signal(v.clone(), Sig::Kill));
    ui.separator();
    act(ui, "Suspend", "SIGSTOP", Action::Signal(v.clone(), Sig::Stop));
    act(ui, "Resume", "SIGCONT", Action::Signal(v.clone(), Sig::Cont));
    act(ui, "Hang up", "SIGHUP", Action::Signal(v.clone(), Sig::Hup));
    act(ui, "Interrupt", "SIGINT", Action::Signal(v.clone(), Sig::Int));
    ui.separator();
    let current = if pids.len() == 1 {
        procs.iter().find(|p| p.pid == pids[0]).map(|p| p.nice)
    } else {
        None
    };
    ui.menu_button("Change priority", |ui| {
        for (label, n) in [
            ("Very high", -20),
            ("High", -10),
            ("Normal", 0),
            ("Low", 10),
            ("Very low", 19),
        ] {
            let check = if current == Some(n) { "✔ " } else { "    " };
            if ui.button(format!("{check}{label}  ({n})")).clicked() {
                intents.push(Intent::Act(Action::Nice(v.clone(), n)));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Custom…").clicked() {
            intents.push(Intent::CustomNice(v.clone()));
            ui.close();
        }
    });
    ui.separator();
    if pids.len() == 1 {
        let pid = pids[0];
        if ui.button("Copy PID").clicked() {
            intents.push(Intent::Copy(pid.to_string()));
            ui.close();
        }
        if let Some(p) = procs.iter().find(|p| p.pid == pid)
            && ui.button("Copy command line").clicked()
        {
            intents.push(Intent::Copy(if p.cmdline.is_empty() {
                p.name.clone()
            } else {
                p.cmdline.clone()
            }));
            ui.close();
        }
        if ui.button("Open file location").clicked() {
            intents.push(Intent::OpenFolder(pid));
            ui.close();
        }
    }
    if ui.add(egui::Button::new("Properties").shortcut_text("Enter")).clicked() {
        for pid in pids {
            intents.push(Intent::Open(*pid));
        }
        ui.close();
    }
}

fn target_names(a: &Action, procs: &[ProcInfo]) -> String {
    let pids = match a {
        Action::Signal(p, _) | Action::Nice(p, _) => p,
    };
    let mut names: Vec<String> = pids
        .iter()
        .take(6)
        .map(|pid| match procs.iter().find(|p| p.pid == *pid) {
            Some(p) => format!("• {} (PID {}, {})", p.name, p.pid, p.user),
            None => format!("• PID {pid}"),
        })
        .collect();
    if pids.len() > 6 {
        names.push(format!("… and {} more", pids.len() - 6));
    }
    names.join("\n")
}

fn details_body(
    ui: &mut Ui,
    pid: i32,
    tab: &mut u8,
    d: &ProcDetails,
    live: Option<&ProcInfo>,
    intents: &mut Vec<Intent>,
) {
    if !d.alive {
        ui.label(RichText::new("Process has exited or is not accessible.").color(t().bad));
        return;
    }
    ui.horizontal(|ui| {
        for (i, t) in ["General", "Memory", "Open files", "Environment"].iter().enumerate() {
            ui.selectable_value(tab, i as u8, *t);
        }
    });
    ui.separator();
    let bottom = 34.0;
    let h = (ui.available_height() - bottom).max(80.0);
    egui::ScrollArea::vertical()
        .max_height(h)
        .auto_shrink([false, true])
        .show(ui, |ui| match *tab {
            0 => {
                egui::Grid::new(("gen", pid))
                    .num_columns(2)
                    .striped(true)
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        let mut kv = |k: &str, v: String| {
                            ui.label(RichText::new(k).weak());
                            ui.add(egui::Label::new(v).wrap());
                            ui.end_row();
                        };
                        if let Some(p) = live {
                            kv("Name", p.name.clone());
                            kv("PID / Parent", format!("{} / {}", p.pid, p.ppid));
                            kv("User", format!("{} (uid {})", p.user, p.uid));
                            kv("Status", fmt::state_name(p.state).to_string());
                            kv("CPU", format!("{:.1}%", p.cpu));
                            kv("Memory (private)", fmt::bytes(p.mem));
                            kv("Resident (RSS)", fmt::bytes(p.rss));
                            kv("Threads", p.threads.to_string());
                            kv("Nice", p.nice.to_string());
                            if let Some(r) = p.read_rate {
                                kv(
                                    "Disk I/O",
                                    format!(
                                        "read {}  ·  write {}",
                                        fmt::rate(r),
                                        fmt::rate(p.write_rate.unwrap_or(0.0))
                                    ),
                                );
                            }
                        }
                        if let Some(t) = d.start_epoch {
                            kv("Started", fmt::local_time(t));
                        }
                        kv(
                            "Executable",
                            d.exe.clone().unwrap_or_else(|| "— (no permission)".into()),
                        );
                        kv("Working dir", d.cwd.clone().unwrap_or_else(|| "—".into()));
                        if let Some(c) = &d.cgroup {
                            kv("cgroup", c.clone());
                        }
                        if let Some(n) = d.fd_count {
                            kv("Open files", n.to_string());
                        }
                        kv("Command line", d.cmdline.join(" "));
                    });
            }
            1 => {
                egui::Grid::new(("mem", pid))
                    .num_columns(2)
                    .striped(true)
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        for (k, v) in &d.status {
                            ui.label(RichText::new(k).weak());
                            ui.label(v);
                            ui.end_row();
                        }
                    });
            }
            2 => {
                if d.open_files.is_empty() {
                    ui.label(RichText::new("No open files visible (another user's process needs root).").weak());
                }
                for (fd, target) in &d.open_files {
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [40.0, 18.0],
                            egui::Label::new(RichText::new(fd.to_string()).monospace().weak()),
                        );
                        ui.label(RichText::new(target).monospace());
                    });
                }
            }
            _ => {
                if d.environ.is_empty() {
                    ui.label(RichText::new("Environment not readable (another user's process needs root).").weak());
                }
                for e in &d.environ {
                    ui.label(RichText::new(e).monospace());
                }
            }
        });
    ui.separator();
    ui.horizontal(|ui| {
        if ui.button("End task").clicked() {
            intents.push(Intent::Act(Action::Signal(vec![pid], Sig::Term)));
        }
        if ui.button("Kill").clicked() {
            intents.push(Intent::Act(Action::Signal(vec![pid], Sig::Kill)));
        }
        if ui.button("Copy command").clicked() {
            intents.push(Intent::Copy(d.cmdline.join(" ")));
        }
        if ui.button("Open file location").clicked() {
            intents.push(Intent::OpenFolder(pid));
        }
    });
}
