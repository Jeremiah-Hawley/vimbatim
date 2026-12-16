/*
 * Speech timer: a countdown/stopwatch view shown in the sidebar or its
 * original dock, plus the WPM readout that turns a selection and a
 * duration into "how fast would I have to read this".
 *
 * `TimerState` (held by `AppState`) is plain data and arithmetic with no GPUI
 * in it, so the parsing, formatting and elapsed maths below are unit-tested
 * directly. The `Timer` view at the bottom is the thin rendering shell.
 */

use gpui::prelude::*;
use gpui::*;
use std::time::{Duration, Instant};

use crate::state::{AppState, DocumentStats};
use crate::theme::{radius, space, Palette};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerMode {
    /// Counts down from the duration typed into the box.
    Countdown,
    /// Counts up from zero.
    Stopwatch,
}

/// The timer's whole model: how much time has been banked from previous run
/// segments, and when the current one (if any) started.
///
/// Storing `running_since: Option<Instant>` rather than decrementing a counter
/// on a tick means the displayed time is always derived from the real clock —
/// a dropped or late repaint can't make the timer drift, which is the failure
/// mode that matters when someone is timing a speech with it.
#[derive(Clone, Debug)]
pub struct TimerState {
    pub visible: bool,
    pub mode: TimerMode,
    /// Text in the countdown's duration box, parsed by `parse_duration`.
    pub input: String,
    /// Time banked from run segments that have already ended.
    accumulated: Duration,
    /// Start of the current run segment; `None` when stopped or paused.
    running_since: Option<Instant>,
    /// Elapsed time at each Lap press, oldest first.
    pub laps: Vec<Duration>,
}

impl Default for TimerState {
    fn default() -> Self {
        TimerState {
            visible: false,
            mode: TimerMode::Countdown,
            // A plausible speech length, so Start works without typing first.
            input: "5:00".to_string(),
            accumulated: Duration::ZERO,
            running_since: None,
            laps: Vec::new(),
        }
    }
}

impl TimerState {
    pub fn is_running(&self) -> bool {
        self.running_since.is_some()
    }

    /// No-op when already running, so a double Start can't bank time twice or
    /// (worse) leave a second tick task running against the same state.
    pub fn start(&mut self) {
        self.start_at(Instant::now());
    }

    pub fn stop(&mut self) {
        self.stop_at(Instant::now());
    }

    /// Banks the lap's *elapsed* time, not the displayed one: in countdown mode
    /// the display runs backwards, and "lap at 4:12 remaining" is far less
    /// useful than "this lap took 48s".
    pub fn lap(&mut self) {
        self.laps.push(self.elapsed());
    }

    /// Clears the clock and the laps but keeps the mode and the typed duration
    /// — Reset means "run it again", not "start configuring from scratch".
    pub fn reset(&mut self) {
        self.accumulated = Duration::ZERO;
        self.running_since = None;
        self.laps.clear();
    }

    pub fn set_mode(&mut self, mode: TimerMode) {
        if self.mode != mode {
            self.mode = mode;
            // A stopwatch's elapsed time means nothing as a countdown's, and
            // vice versa; carrying it over just produces a confusing number.
            self.reset();
        }
    }

    /// The countdown's configured length, or `None` when the box holds
    /// something unparseable. Meaningless in stopwatch mode.
    pub fn target(&self) -> Option<Duration> {
        parse_duration(&self.input)
    }

    pub fn elapsed(&self) -> Duration {
        self.elapsed_at(Instant::now())
    }

    /// What the big readout shows: time remaining when counting down (floored
    /// at zero, so an overrun sits at 0:00 rather than going negative), time
    /// elapsed when counting up.
    pub fn displayed(&self) -> Duration {
        self.displayed_at(Instant::now())
    }

    // ── `_at` variants: the same logic with the clock injected, so tests can
    //    drive it without sleeping ────────────────────────────────────────────

    pub fn start_at(&mut self, now: Instant) {
        if self.running_since.is_none() {
            self.running_since = Some(now);
        }
    }

    pub fn stop_at(&mut self, now: Instant) {
        if let Some(since) = self.running_since.take() {
            self.accumulated += now.saturating_duration_since(since);
        }
    }

    pub fn elapsed_at(&self, now: Instant) -> Duration {
        match self.running_since {
            Some(since) => self.accumulated + now.saturating_duration_since(since),
            None => self.accumulated,
        }
    }

    pub fn displayed_at(&self, now: Instant) -> Duration {
        let elapsed = self.elapsed_at(now);
        match self.mode {
            TimerMode::Stopwatch => elapsed,
            TimerMode::Countdown => self
                .target()
                .unwrap_or(Duration::ZERO)
                .saturating_sub(elapsed),
        }
    }

    /// Countdown only: how far past the target the clock has run.
    pub fn overtime_at(&self, now: Instant) -> Option<Duration> {
        if self.mode != TimerMode::Countdown {
            return None;
        }
        let target = self.target()?;
        let elapsed = self.elapsed_at(now);
        (elapsed > target).then(|| elapsed - target)
    }

    /// Countdown only: the alerts (in remaining seconds) passed between `before`
    /// and `now`. An alert fires once, on the crossing, not on every later call.
    pub fn crossed_alerts(&self, before: Instant, now: Instant, alerts: &[u64]) -> Vec<u64> {
        if self.mode != TimerMode::Countdown {
            return Vec::new();
        }
        let target = self.target().unwrap_or(Duration::ZERO);
        let remaining = |at: Instant| target.saturating_sub(self.elapsed_at(at)).as_secs();
        let (was, is) = (remaining(before), remaining(now));
        alerts
            .iter()
            .copied()
            .filter(|&a| was > a && is <= a)
            .collect()
    }

    /// Sets the countdown's remaining time (typed by the user). Ignored while
    /// running or in stopwatch mode.
    pub fn set_remaining(&mut self, remaining: Duration) {
        if self.is_running() || self.mode == TimerMode::Stopwatch {
            return;
        }
        self.accumulated = self
            .target()
            .unwrap_or(Duration::ZERO)
            .saturating_sub(remaining);
    }
}

/// Parses the duration box: `"90"` (seconds), `"1:30"` (m:ss), `"1:02:03"`
/// (h:mm:ss). Returns `None` for anything else — empty, non-numeric, or more
/// than three parts — so the caller can leave the timer unstartable rather
/// than guess at a length.
///
/// Deliberately does *not* require the minutes/seconds parts to be < 60:
/// `"0:90"` is a perfectly clear way to type ninety seconds.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut secs: u64 = 0;
    for part in &parts {
        secs = secs
            .checked_mul(60)?
            .checked_add(part.trim().parse::<u64>().ok()?)?;
    }
    Some(Duration::from_secs(secs))
}

/// `m:ss`, widening to `h:mm:ss` only once there's an hour to show — a speech
/// timer spends all its time in the two-field form.
pub fn format_duration(d: Duration) -> String {
    let total = d.as_secs();
    let (hours, minutes, seconds) = (total / 3600, (total % 3600) / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Words per minute needed to read `words` in `over`. `None` when the duration
/// is zero — the answer is "infinity", which is not a number to show someone.
pub fn words_per_minute(words: usize, over: Duration) -> Option<u32> {
    let secs = over.as_secs_f64();
    if secs <= 0.0 {
        return None;
    }
    Some((words as f64 * 60.0 / secs).round() as u32)
}

/// Timer presets: `Name=a,b,c,d` separated by `;` (three speech minutes, then
/// prep minutes). Entries without exactly four numbers or without a name are
/// skipped.
pub fn parse_profiles(s: &str) -> Vec<(String, [u16; 4])> {
    s.split(';')
        .filter_map(|entry| {
            let (name, nums) = entry.split_once('=')?;
            let nums: Vec<u16> = nums
                .split(',')
                .map(|n| n.trim().parse().ok())
                .collect::<Option<_>>()?;
            let nums: [u16; 4] = nums.try_into().ok()?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_string(), nums))
        })
        .collect()
}

/// A reader's speed: `wpm` for reading the body, `fast_wpm` (if set) for tags
/// and cites.
#[derive(Clone, Debug)]
pub struct Reader {
    pub name: String,
    pub wpm: u32,
    pub fast_wpm: Option<u32>,
}

/// Readers as `Name=wpm[/fast_wpm]` separated by `;`. Malformed entries and
/// zero rates are skipped.
pub fn parse_readers(s: &str) -> Vec<Reader> {
    s.split(';')
        .filter_map(|entry| {
            let (name, rates) = entry.split_once('=')?;
            let (wpm, fast) = match rates.split_once('/') {
                Some((w, f)) => (w, Some(f)),
                None => (rates, None),
            };
            let wpm: u32 = wpm.trim().parse().ok()?;
            let fast_wpm = match fast {
                Some(f) => Some(f.trim().parse::<u32>().ok().filter(|&v| v > 0)?),
                None => None,
            };
            let name = name.trim();
            (wpm > 0 && !name.is_empty()).then(|| Reader {
                name: name.to_string(),
                wpm,
                fast_wpm,
            })
        })
        .collect()
}

/// Seconds to read the document aloud at `r`'s rates: tags and cites at the
/// fast rate (or the normal one), highlighted body text at the normal rate.
pub fn read_seconds(s: &DocumentStats, r: &Reader) -> u64 {
    let fast = r.fast_wpm.unwrap_or(r.wpm) as f64;
    let quick = ((s.tag_words + s.cite_words) as f64 * 60.0 / fast).round() as u64;
    let body = (s.highlighted_words as f64 * 60.0 / r.wpm as f64).round() as u64;
    quick + body
}

/// One key typed into a time box: Backspace deletes, digits and `:` append,
/// anything else (which would just make `parse_duration` fail) is ignored.
fn edit_time_text(input: &mut String, key: &str) {
    match key {
        "backspace" => {
            input.pop();
        }
        k if k.len() == 1
            && input.len() < 8
            && (k.chars().all(|c| c.is_ascii_digit()) || k == ":") =>
        {
            input.push_str(k)
        }
        _ => {}
    }
}

#[derive(Clone, Debug)]
pub struct PrepTimerState {
    pub team: usize,
    pub remaining: [Duration; 2],
    running_since: Option<Instant>,
}

impl PrepTimerState {
    pub fn new(minutes: u16) -> Self {
        let duration = Duration::from_secs(minutes as u64 * 60);
        Self {
            team: 0,
            remaining: [duration; 2],
            running_since: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running_since.is_some()
    }
    pub fn set_remaining(&mut self, values: [Duration; 2]) {
        self.remaining = values;
    }
    pub fn displayed(&self) -> Duration {
        let elapsed = self.running_since.map_or(Duration::ZERO, |s| {
            Instant::now().saturating_duration_since(s)
        });
        self.remaining[self.team].saturating_sub(elapsed)
    }
    pub fn start(&mut self) {
        if self.running_since.is_none() {
            self.running_since = Some(Instant::now());
        }
    }
    pub fn stop(&mut self) {
        if let Some(start) = self.running_since.take() {
            self.remaining[self.team] = self.remaining[self.team].saturating_sub(start.elapsed());
        }
    }
    pub fn reset(&mut self, minutes: u16) {
        self.stop();
        self.remaining[self.team] = Duration::from_secs(minutes as u64 * 60);
    }
    pub fn select_team(&mut self, team: usize) {
        self.stop();
        self.team = team.min(1);
    }
}

/// Timer view shared by the sidebar panel, the original dock and the pop-out
/// window. Every instance reads the one `TimerState` in `AppState`.
pub struct Timer {
    state: Entity<AppState>,
    /// Focus for the countdown duration box — same typable-box pattern as the
    /// ribbon's font-size control.
    input_focus: FocusHandle,
    /// Focus for the readout while it is being typed into.
    remaining_focus: FocusHandle,
    /// The time being typed over the paused readout, `None` when not editing.
    remaining_input: Option<String>,
    /// True while a repaint loop is running, so a second Start can't spawn a
    /// second one.
    ticking: bool,
    /// The readout flashes until then after an alert is crossed.
    flash_until: Option<Instant>,
    /// This instance lives in the pop-out window.
    popped: bool,
    /// `Card m:ss · Left m:ss` for the first reader, keyed on
    /// `AppState::read_time_key` so a tick doesn't recount the document.
    read_times: Option<((usize, u64, usize), String)>,
}

impl Timer {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Timer {
            state,
            input_focus: cx.focus_handle(),
            remaining_focus: cx.focus_handle(),
            remaining_input: None,
            ticking: false,
            flash_until: None,
            popped: false,
            read_times: None,
        }
    }

    /// Repaints while the clock runs. GPUI has no "render every frame" mode:
    /// nothing about the app changes when a second passes, so the view has to
    /// wake itself. Exits as soon as the timer stops, so a paused or closed
    /// timer costs nothing.
    fn start_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            // The previous tick's instant: an alert fires on the one tick
            // that crosses it, never again on later repaints.
            let mut prev = Instant::now();
            loop {
                // Fast enough that the seconds digit never looks stuck,
                // slow enough to be invisible on a battery.
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let keep_going = this.update(cx, |this: &mut Timer, cx| {
                    let now = Instant::now();
                    let state = this.state.read(cx);
                    let alerts: Vec<u64> = state
                        .preferences()
                        .timer_alerts
                        .split(',')
                        .filter_map(|a| a.trim().parse().ok())
                        .collect();
                    // ponytail: no sound. GPUI has no audio API; flashing is
                    // the alert. Add a beep if a cross-platform need appears.
                    if !state
                        .ui()
                        .timer
                        .crossed_alerts(prev, now, &alerts)
                        .is_empty()
                    {
                        this.flash_until = Some(now + Duration::from_secs(1));
                    }
                    prev = now;
                    let running =
                        state.ui().timer.is_running() || state.ui().prep_timer.is_running();
                    if !running {
                        this.ticking = false;
                    }
                    cx.notify();
                    running
                });
                // `Err` means the view is gone (window closed) — stop rather
                // than spin forever against a dead entity.
                match keep_going {
                    Ok(true) => continue,
                    _ => return,
                }
            }
        })
        .detach();
    }

    /// Opens the timer in its own always-on-top window. A second call while
    /// it is open does nothing.
    pub fn pop_out(state: Entity<AppState>, cx: &mut App) {
        if state.read(cx).ui().timer_popped_out {
            return;
        }
        state.update(cx, |s, cx| {
            s.set_timer_popped_out(true);
            cx.notify();
        });
        let result = cx.open_window(
            WindowOptions {
                kind: WindowKind::PopUp,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    // ponytail: the plan's 260x170 clips the prep timer; sized
                    // to the whole panel instead.
                    size(px(300.), px(460.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Timer".into()),
                    ..Default::default()
                }),
                is_resizable: false,
                ..Default::default()
            },
            |window, cx| {
                let on_close = state.clone();
                window.on_window_should_close(cx, move |_, cx| {
                    on_close.update(cx, |s, cx| {
                        s.set_timer_popped_out(false);
                        cx.notify();
                    });
                    true
                });
                cx.new(|cx| Timer {
                    popped: true,
                    ..Timer::new(state.clone(), cx)
                })
            },
        );
        if result.is_err() {
            state.update(cx, |s, cx| {
                s.set_timer_popped_out(false);
                cx.notify();
            });
        }
    }

    /// Typed over the paused readout: Enter applies it as the time remaining,
    /// Escape cancels.
    fn handle_remaining_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.remaining_input.as_mut() else {
            return;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                if let Some(d) = parse_duration(input) {
                    self.state.update(cx, |s, cx| {
                        s.timer_mut().set_remaining(d);
                        cx.notify();
                    });
                }
                self.remaining_input = None;
            }
            "escape" => self.remaining_input = None,
            k => edit_time_text(input, k),
        }
        cx.notify();
    }

    fn handle_input_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.clone();
        self.state.update(cx, |state, _cx| {
            edit_time_text(&mut state.timer_mut().input, &key)
        });
        cx.notify();
    }

    fn button(
        &self,
        id: &'static str,
        label: impl Into<SharedString> + 'static,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut TimerState) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.0))
            .px(px(12.0))
            .rounded(px(radius::MD))
            .text_xs()
            .border_1()
            .border_color(rgb(p.border_subtle))
            .bg(rgb(p.chrome_elevated))
            .text_color(rgb(if enabled { p.text } else { p.text_faint }))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.chrome_hover)))
                    .active(move |s| s.bg(rgb(p.chrome_active)))
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.state.update(cx, |state, cx| {
                            on_click(state.timer_mut());
                            cx.notify();
                        });
                        // Cheap to call when nothing started: it returns
                        // immediately unless the clock is actually running.
                        if this.state.read(cx).ui().timer.is_running() {
                            this.start_ticking(cx);
                        }
                        cx.notify();
                    }))
            })
            .child(label.into())
            .into_any_element()
    }

    fn prep_button(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut crate::timer::PrepTimerState) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.0))
            .px(px(10.0))
            .rounded(px(radius::MD))
            .text_xs()
            .border_1()
            .border_color(rgb(p.border_subtle))
            .text_color(rgb(if enabled { p.text } else { p.text_faint }))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.state.update(cx, |state, cx| {
                            on_click(state.prep_timer_mut());
                            state.save_prep_timer();
                            cx.notify();
                        });
                        cx.notify();
                    }))
            })
            .child(label)
            .into_any_element()
    }

    fn mode_tab(
        &self,
        id: &'static str,
        label: &'static str,
        mode: TimerMode,
        current: TimerMode,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = mode == current;
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h(px(22.0))
            .px(px(10.0))
            .rounded(px(radius::MD))
            .text_xs()
            .cursor_pointer()
            .bg(rgb(if selected {
                p.accent
            } else {
                p.chrome_elevated
            }))
            .text_color(rgb(if selected { 0xffffff } else { p.text_muted }))
            .hover(move |s| s.text_color(rgb(if selected { 0xffffff } else { p.text })))
            .on_click(cx.listener(move |this, _ev, _window, cx| {
                this.state.update(cx, |state, cx| {
                    state.timer_mut().set_mode(mode);
                    cx.notify();
                });
                cx.notify();
            }))
            .child(label)
            .into_any_element()
    }

    /// The WPM line. Only shown while the clock is stopped: the whole point is
    /// to answer "can I read this in that time", which is a question about a
    /// duration sitting still.
    fn wpm_row(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let words = state.spoken_words_in_selection();
        // Elapsed, not `displayed()` — in Countdown mode `displayed()` is time
        // *remaining*, the opposite of what a words-per-minute calculation
        // needs (checklist: "Fix timer functionality to use the amount of
        // time gone... currently it uses the time left on the clock").
        let over = state.ui().timer.elapsed();

        let (label, muted) = match words {
            // Deliberately the user's own wording — the hint has to say what to
            // do, and "select text read to calculate wpm" says it.
            None => ("select text read to calculate wpm".to_string(), true),
            Some(0) => ("selection has no text read aloud".to_string(), true),
            Some(words) => match words_per_minute(words, over) {
                Some(wpm) => (
                    format!(
                        "{wpm} wpm to read {words} words in {}",
                        format_duration(over)
                    ),
                    false,
                ),
                None => ("set a time to calculate wpm".to_string(), true),
            },
        };

        div()
            .text_xs()
            .text_color(rgb(if muted { p.text_faint } else { p.text }))
            .child(label)
            .into_any_element()
    }
}

impl Render for Timer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (running_now, popped_elsewhere, key) = {
            let state = self.state.read(cx);
            let ui = state.ui();
            (
                ui.timer.is_running() || ui.prep_timer.is_running(),
                ui.timer_popped_out && !self.popped,
                state.read_time_key(),
            )
        };
        if popped_elsewhere {
            let p = self.state.read(cx).current_palette();
            return div()
                .p(px(12.0))
                .text_xs()
                .text_color(rgb(p.text_muted))
                .child("Timer popped out")
                .into_any_element();
        }
        // A view shown again (the pop-out closed) picks a running clock back up.
        if running_now {
            self.start_ticking(cx);
        }
        if self.read_times.as_ref().map(|(k, _)| Some(*k)) != Some(key) {
            self.read_times = key.and_then(|k| {
                let state = self.state.read(cx);
                let reader = parse_readers(&state.preferences().readers)
                    .into_iter()
                    .next()?;
                let (card, left) = state.card_and_left_stats();
                let card = card.map_or("–".into(), |c| {
                    format_duration(Duration::from_secs(read_seconds(&c, &reader)))
                });
                let left = format_duration(Duration::from_secs(read_seconds(&left, &reader)));
                Some((k, format!("Card {card} · Left {left}")))
            });
        }
        let read_times = self.read_times.as_ref().map(|(_, t)| t.clone());
        let flashing = self.flash_until.is_some_and(|t| Instant::now() < t);
        let remaining_input = self.remaining_input.clone();
        let state = self.state.read(cx);
        let p = state.current_palette();
        let in_sidebar = self.popped || state.preferences().timer_panel_enabled;
        let overtime = state.ui().timer.overtime_at(Instant::now());
        let profiles = parse_profiles(&state.preferences().timer_profiles);
        let profile = state.preferences().timer_profile.clone();
        let mode = state.ui().timer.mode;
        let running = state.ui().timer.is_running();
        let prep_running = state.ui().prep_timer.is_running();
        let prep_display = format_duration(state.ui().prep_timer.displayed());
        let prep_team = state.ui().prep_timer.team;
        let prep_default = state.preferences().prep_time_minutes;
        let speech_defaults = [
            state.preferences().speech_time_minutes,
            state.preferences().speech_time_2_minutes,
            state.preferences().speech_time_3_minutes,
        ];
        let display = match (&remaining_input, overtime) {
            (Some(typed), _) => format!("{typed}_"),
            (None, Some(over)) => format!("-{}", format_duration(over)),
            (None, None) => format_duration(state.ui().timer.displayed()),
        };
        let input = state.ui().timer.input.clone();
        let unparseable = mode == TimerMode::Countdown && state.ui().timer.target().is_none();
        // Newest first: the lap you just took is the one you're reading.
        let laps: Vec<(usize, String)> = state
            .ui()
            .timer
            .laps
            .iter()
            .enumerate()
            .rev()
            .take(4)
            .map(|(i, d)| (i + 1, format_duration(*d)))
            .collect();

        div()
            .w_full()
            .bg(rgb(if in_sidebar { p.sidebar } else { p.chrome }))
            .when(!in_sidebar, |d| {
                d.border_1()
                    .border_color(rgb(p.border))
                    .rounded(px(8.0))
                    .shadow_lg()
            })
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .p(px(12.0))
            // Without this every click inside the panel also reaches
            // `MainWindow`'s window-spanning handlers (which blur focus and
            // close menus) — the same trap documented in `settings_modal.rs`.
            .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
            // ── Title row ────────────────────────────────────────────────
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(space::XXS))
                            .child(self.mode_tab(
                                "timer-mode-countdown",
                                "Timer",
                                TimerMode::Countdown,
                                mode,
                                p,
                                cx,
                            ))
                            .child(self.mode_tab(
                                "timer-mode-stopwatch",
                                "Stopwatch",
                                TimerMode::Stopwatch,
                                mode,
                                p,
                                cx,
                            )),
                    )
                    .when(!in_sidebar, |d| {
                        d.child(
                            div()
                                .id("timer-close")
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(radius::MD))
                                .cursor_pointer()
                                .text_color(rgb(p.text_muted))
                                .hover(move |s| s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text)))
                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.timer_mut().visible = false;
                                        cx.notify();
                                    });
                                }))
                                .child(crate::icons::icon(
                                    crate::icons::Icon::TabClose,
                                    p.text_muted,
                                    12.0,
                                )),
                        )
                    }),
            )
            // ── The clock ────────────────────────────────────────────────
            // Paused countdown: click the readout to type what remains.
            .child(
                div()
                    .id("timer-readout")
                    .track_focus(&self.remaining_focus)
                    .on_key_down(cx.listener(Self::handle_remaining_key))
                    .flex()
                    .justify_center()
                    .py(px(2.0))
                    .rounded(px(radius::MD))
                    .text_size(px(34.0))
                    .font_family(crate::text_editor::FONT_FAMILY)
                    .font_weight(FontWeight::BOLD)
                    .when(flashing, |d| d.bg(rgb(p.accent_wash)))
                    .text_color(rgb(if overtime.is_some() {
                        p.accent_alt
                    } else if running || remaining_input.is_some() {
                        p.text
                    } else {
                        p.text_muted
                    }))
                    .when(!running && mode == TimerMode::Countdown, |d| {
                        d.cursor_pointer().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _ev, window, cx| {
                                cx.stop_propagation();
                                this.remaining_input = Some(String::new());
                                this.remaining_focus.clone().focus(window, cx);
                                cx.notify();
                            }),
                        )
                    })
                    .child(display),
            )
            .when_some(read_times, |d, t| {
                d.child(
                    div()
                        .flex()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(p.text_muted))
                        .child(t),
                )
            })
            // ── Countdown length ─────────────────────────────────────────
            .when(mode == TimerMode::Countdown, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(space::XS))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(p.text_muted))
                                .child("Count down from"),
                        )
                        .child(
                            div()
                                .id("timer-input")
                                .track_focus(&self.input_focus)
                                .on_key_down(cx.listener(Self::handle_input_key))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(64.0))
                                .h(px(24.0))
                                .rounded(px(radius::MD))
                                .bg(rgb(p.chrome_elevated))
                                .text_sm()
                                .font_family(crate::text_editor::FONT_FAMILY)
                                .text_color(rgb(if unparseable { p.accent_alt } else { p.text }))
                                .cursor_pointer()
                                .border_1()
                                .border_color(rgb(if unparseable {
                                    p.accent_alt
                                } else {
                                    p.border_subtle
                                }))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, window, cx| {
                                        cx.stop_propagation();
                                        this.input_focus.clone().focus(window, cx);
                                        cx.notify();
                                    }),
                                )
                                .child(input),
                        ),
                )
            })
            // ── Profiles: each rewrites the presets below ────────────────
            .when(mode == TimerMode::Countdown && !profiles.is_empty(), |d| {
                // ponytail: a chip row, not a dropdown; fine for the few
                // profiles a debater keeps.
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_center()
                        .gap(px(space::XXS))
                        .children(profiles.into_iter().enumerate().map(|(i, (name, _))| {
                            let selected = name == profile;
                            let label = name.clone();
                            div()
                                .id(("timer-profile", i))
                                .px(px(8.0))
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .rounded(px(radius::MD))
                                .text_xs()
                                .cursor_pointer()
                                .bg(rgb(if selected {
                                    p.accent
                                } else {
                                    p.chrome_elevated
                                }))
                                .text_color(rgb(if selected { 0xffffff } else { p.text_muted }))
                                .on_click(cx.listener(move |this, _ev, _window, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.apply_timer_profile(&name);
                                        cx.notify();
                                    });
                                }))
                                .child(label)
                        })),
                )
            })
            // ── Speech presets ───────────────────────────────────────────
            .when(mode == TimerMode::Countdown, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_center()
                        .gap(px(space::XXS))
                        .child(self.button(
                            "timer-preset-1",
                            format!("{} min", speech_defaults[0]),
                            true,
                            p,
                            cx,
                            move |t| {
                                t.input = format!("{}:00", speech_defaults[0]);
                                t.reset();
                            },
                        ))
                        .child(self.button(
                            "timer-preset-2",
                            format!("{} min", speech_defaults[1]),
                            true,
                            p,
                            cx,
                            move |t| {
                                t.input = format!("{}:00", speech_defaults[1]);
                                t.reset();
                            },
                        ))
                        .child(self.button(
                            "timer-preset-3",
                            format!("{} min", speech_defaults[2]),
                            true,
                            p,
                            cx,
                            move |t| {
                                t.input = format!("{}:00", speech_defaults[2]);
                                t.reset();
                            },
                        )),
                )
            })
            // ── Transport ────────────────────────────────────────────────
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_center()
                    .gap(px(space::XXS))
                    .child(self.button("timer-start", "Start", !running, p, cx, |t| t.start()))
                    .child(self.button("timer-stop", "Stop", running, p, cx, |t| t.stop()))
                    .child(self.button("timer-lap", "Lap", running, p, cx, |t| t.lap()))
                    .child(self.button("timer-reset", "Reset", true, p, cx, |t| t.reset())),
            )
            // ── Per-team prep timer ──────────────────────────────────────
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(space::XXS))
                    .border_t_1()
                    .border_color(rgb(p.border_subtle))
                    .pt(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child("Prep time"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(space::XXS))
                                    .child(self.prep_button(
                                        "prep-team-a",
                                        "Team 1",
                                        true,
                                        p,
                                        cx,
                                        |t| t.select_team(0),
                                    ))
                                    .child(self.prep_button(
                                        "prep-team-b",
                                        "Team 2",
                                        true,
                                        p,
                                        cx,
                                        |t| t.select_team(1),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_center()
                            .items_center()
                            .gap(px(space::XS))
                            .child(div().text_lg().child(prep_display))
                            .child(self.prep_button(
                                "prep-start",
                                "Start",
                                !prep_running,
                                p,
                                cx,
                                |t| t.start(),
                            ))
                            .child(self.prep_button(
                                "prep-stop",
                                "Stop",
                                prep_running,
                                p,
                                cx,
                                |t| t.stop(),
                            ))
                            .child(self.prep_button(
                                "prep-reset",
                                "Reset",
                                true,
                                p,
                                cx,
                                move |t| t.reset(prep_default),
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.text_faint))
                            .child(format!("Team {}", prep_team + 1)),
                    ),
            )
            // ── Laps ─────────────────────────────────────────────────────
            .when(!laps.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .children(laps.into_iter().map(|(n, time)| {
                            div()
                                .flex()
                                .flex_row()
                                .justify_between()
                                .text_xs()
                                .text_color(rgb(p.text_muted))
                                .child(format!("Lap {n}"))
                                .child(time)
                        })),
                )
            })
            // ── WPM ──────────────────────────────────────────────────────
            .when(!running, |d| {
                d.child(div().h(px(1.0)).bg(rgb(p.border_subtle)))
                    .child(self.wpm_row(p, cx))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Named imports, not `use super::*` — that would re-glob `gpui::*`, whose
    // own `test` attribute macro then shadows the standard one and expands
    // into itself ("recursion limit reached while expanding `#[test]`").
    use super::{
        format_duration, parse_duration, parse_profiles, parse_readers, read_seconds,
        words_per_minute, PrepTimerState, Reader, TimerMode, TimerState,
    };
    use crate::state::DocumentStats;
    use std::time::{Duration, Instant};

    fn countdown(target: &str) -> TimerState {
        TimerState {
            input: target.into(),
            ..TimerState::default()
        }
    }

    #[test]
    fn overtime_counts_up_after_zero() {
        let t0 = Instant::now();
        let mut t = countdown("1:00");
        t.start_at(t0);
        assert_eq!(
            t.overtime_at(t0 + Duration::from_secs(75)),
            Some(Duration::from_secs(15))
        );
        assert_eq!(t.overtime_at(t0 + Duration::from_secs(59)), None);
        let mut sw = TimerState::default();
        sw.set_mode(TimerMode::Stopwatch);
        sw.start_at(t0);
        assert_eq!(sw.overtime_at(t0 + Duration::from_secs(500)), None);
    }

    #[test]
    fn alerts_fire_once_per_crossing() {
        let t0 = Instant::now();
        let mut t = countdown("2:00");
        t.start_at(t0);
        let at = |s| t0 + Duration::from_secs(s);
        assert_eq!(t.crossed_alerts(at(59), at(61), &[60, 30]), [60]);
        assert!(t.crossed_alerts(at(61), at(62), &[60, 30]).is_empty());
        assert_eq!(t.crossed_alerts(at(80), at(95), &[60, 30]), [30]);
    }

    #[test]
    fn typing_a_time_into_a_paused_countdown_sets_what_remains() {
        let mut t = countdown("9:00");
        t.set_remaining(Duration::from_secs(270));
        assert_eq!(t.displayed(), Duration::from_secs(270));
        t.start_at(Instant::now());
        t.set_remaining(Duration::from_secs(10)); // ignored while running
        assert!(t.displayed() > Duration::from_secs(200));
    }

    #[test]
    fn parse_profiles_reads_entries_and_skips_malformed_ones() {
        let v = parse_profiles("College=9,3,6,10;HS=8,3,5,8;Bad=1,2;=1,2,3,4");
        assert_eq!(
            v,
            [
                ("College".to_string(), [9, 3, 6, 10]),
                ("HS".to_string(), [8, 3, 5, 8])
            ]
        );
    }

    #[test]
    fn read_seconds_splits_fast_and_slow_words() {
        let s = DocumentStats {
            tag_words: 60,
            highlighted_words: 250,
            ..Default::default()
        };
        let r = Reader {
            name: "Me".into(),
            wpm: 250,
            fast_wpm: Some(300),
        };
        assert_eq!(read_seconds(&s, &r), 72); // 12 s of tag at 300 + 60 s of highlight at 250
        let slow = Reader {
            name: "Me".into(),
            wpm: 250,
            fast_wpm: None,
        };
        assert_eq!(read_seconds(&s, &slow), 14 + 60); // 60 tag words at 250 = 14.4 -> 14
    }

    #[test]
    fn parse_readers_handles_fast_rates_and_junk() {
        let v = parse_readers("Me=250/300;Amy=200;bad;Zero=0");
        assert_eq!(v.len(), 2);
        assert_eq!(
            (v[0].name.as_str(), v[0].wpm, v[0].fast_wpm),
            ("Me", 250, Some(300))
        );
        assert_eq!((v[1].wpm, v[1].fast_wpm), (200, None));
    }

    #[test]
    fn parses_every_accepted_duration_shape() {
        assert_eq!(parse_duration("90"), Some(Duration::from_secs(90)));
        assert_eq!(parse_duration("1:30"), Some(Duration::from_secs(90)));
        assert_eq!(parse_duration("1:02:03"), Some(Duration::from_secs(3723)));
        assert_eq!(parse_duration(" 5:00 "), Some(Duration::from_secs(300)));
        // Over-60 parts are legal: "0:90" is an unambiguous ninety seconds.
        assert_eq!(parse_duration("0:90"), Some(Duration::from_secs(90)));
    }

    #[test]
    fn rejects_input_it_cannot_turn_into_a_time() {
        for bad in ["", "  ", "abc", "1:2:3:4", "1:", "-5", "5.5"] {
            assert_eq!(parse_duration(bad), None, "{bad:?} should not parse");
        }
    }

    #[test]
    fn formats_minutes_and_only_widens_for_hours() {
        assert_eq!(format_duration(Duration::from_secs(0)), "0:00");
        assert_eq!(format_duration(Duration::from_secs(9)), "0:09");
        assert_eq!(format_duration(Duration::from_secs(605)), "10:05");
        assert_eq!(format_duration(Duration::from_secs(3600)), "1:00:00");
        assert_eq!(format_duration(Duration::from_secs(3723)), "1:02:03");
    }

    /// Stop/start banks each segment instead of restarting the clock — the
    /// behaviour that makes Stop a pause rather than a reset.
    #[test]
    fn pausing_and_resuming_accumulates_both_segments() {
        let t0 = Instant::now();
        let mut timer = TimerState {
            mode: TimerMode::Stopwatch,
            ..TimerState::default()
        };

        timer.start_at(t0);
        timer.stop_at(t0 + Duration::from_secs(10));
        assert_eq!(
            timer.elapsed_at(t0 + Duration::from_secs(999)),
            Duration::from_secs(10)
        );

        timer.start_at(t0 + Duration::from_secs(20));
        assert_eq!(
            timer.elapsed_at(t0 + Duration::from_secs(25)),
            Duration::from_secs(15)
        );
    }

    #[test]
    fn a_second_start_does_not_rebase_a_running_clock() {
        let t0 = Instant::now();
        let mut timer = TimerState {
            mode: TimerMode::Stopwatch,
            ..TimerState::default()
        };

        timer.start_at(t0);
        timer.start_at(t0 + Duration::from_secs(5));

        assert_eq!(
            timer.elapsed_at(t0 + Duration::from_secs(10)),
            Duration::from_secs(10)
        );
    }

    #[test]
    fn countdown_shows_time_remaining_and_floors_at_zero() {
        let t0 = Instant::now();
        let mut timer = TimerState {
            input: "1:00".into(),
            ..TimerState::default()
        };
        timer.start_at(t0);

        assert_eq!(
            timer.displayed_at(t0 + Duration::from_secs(20)),
            Duration::from_secs(40)
        );
        // Overrunning parks at 0:00 rather than going negative (or panicking
        // on a `Duration` subtraction overflow).
        assert_eq!(
            timer.displayed_at(t0 + Duration::from_secs(90)),
            Duration::ZERO
        );
    }

    #[test]
    fn an_unparseable_countdown_length_reads_as_zero_rather_than_panicking() {
        let timer = TimerState {
            input: "oops".into(),
            ..TimerState::default()
        };
        assert_eq!(timer.target(), None);
        assert_eq!(timer.displayed_at(Instant::now()), Duration::ZERO);
    }

    /// Laps record elapsed time, so they read the same in both modes.
    #[test]
    fn laps_record_elapsed_not_the_countdown_display() {
        let t0 = Instant::now();
        let mut timer = TimerState {
            input: "5:00".into(),
            ..TimerState::default()
        };
        timer.start_at(t0);
        timer.stop_at(t0 + Duration::from_secs(48));

        timer.lap();

        assert_eq!(timer.laps, vec![Duration::from_secs(48)]);
    }

    #[test]
    fn prep_timer_keeps_each_team_on_its_own_clock() {
        let mut prep = PrepTimerState::new(3);
        prep.remaining[0] = Duration::from_secs(20);
        prep.select_team(1);
        prep.remaining[1] = Duration::from_secs(40);
        prep.select_team(0);
        assert_eq!(prep.remaining[0], Duration::from_secs(20));
        prep.select_team(1);
        assert_eq!(prep.remaining[1], Duration::from_secs(40));
    }

    #[test]
    fn switching_mode_clears_a_clock_that_would_be_meaningless_in_the_other() {
        let t0 = Instant::now();
        let mut timer = TimerState {
            mode: TimerMode::Stopwatch,
            ..TimerState::default()
        };
        timer.start_at(t0);
        timer.stop_at(t0 + Duration::from_secs(30));
        timer.lap();

        timer.set_mode(TimerMode::Countdown);

        assert_eq!(timer.elapsed(), Duration::ZERO);
        assert!(timer.laps.is_empty());
        assert!(!timer.is_running());
        // The typed length survives — Reset means "run it again".
        assert_eq!(timer.input, "5:00");
    }

    #[test]
    fn wpm_is_words_scaled_to_a_minute() {
        assert_eq!(words_per_minute(300, Duration::from_secs(60)), Some(300));
        assert_eq!(words_per_minute(300, Duration::from_secs(120)), Some(150));
        assert_eq!(words_per_minute(100, Duration::from_secs(30)), Some(200));
        // No duration means no answer, rather than a division by zero.
        assert_eq!(words_per_minute(300, Duration::ZERO), None);
    }
}
