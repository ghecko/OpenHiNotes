//! Which microphone a dictation is recorded with, and what happens when that
//! microphone is muted.
//!
//! The user keeps one list for all the places they work in: the microphones
//! they want, in order of preference, and the ones never to be used (a
//! docking station that announces a microphone nobody can speak into). The
//! first of the list that is plugged in is used; when none is, the default
//! one of Windows, unless it is one of those never to be used.
//!
//! A meeting application that mutes a USB microphone often does it in the
//! device itself, and the device is then silent for every application. This
//! app does not unmute it: that could open the microphone in the meeting.
//! Instead, when the microphone in use sends nothing but silence, the next
//! one of the list is opened next to it. Both are recorded, and the one that
//! heard something is kept: a microphone that is only quiet until somebody
//! speaks loses nothing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::audio::{self, Recorder, Recording};
use crate::diag;

/// How often the microphones in use are looked at
const LOOK_EVERY: Duration = Duration::from_millis(40);
/// A microphone that delivered this many seconds of nothing but zeros is
/// taken for a muted one
const MUTED_AFTER: f32 = 0.25;
/// An opened microphone that has delivered nothing at all after this long
/// gets another one next to it
const NO_AUDIO_AFTER: Duration = Duration::from_millis(700);
/// Longest wait for a first microphone, when several refuse one after the other
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);
/// Seconds of sound that make a microphone one that hears: less is a click
const HEARS: f32 = 0.3;

/// The microphones the user wants, and the ones they do not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choice {
    /// Names or parts of names ("HiDock"), the preferred one first
    pub order: Vec<String>,
    /// Names of the ones never to be used
    pub never: Vec<String>,
}

/// A name without what changes from one computer or USB port to the next:
/// Windows calls the same device "Microphone (HiDock H1)" on one port and
/// "Microphone (2- HiDock H1)" on another.
fn plain(name: &str) -> String {
    let name = name.trim().to_lowercase();
    let Some(open) = name.find('(') else {
        return name;
    };
    let (before, inside) = name.split_at(open + 1);
    let digits = inside.chars().take_while(char::is_ascii_digit).count();
    match inside[digits..].strip_prefix("- ") {
        Some(rest) if digits > 0 => format!("{before}{rest}"),
        _ => name,
    }
}

/// The microphone among `names` that `entry` of a list stands for: the one
/// with that name, else the first whose name contains it.
pub fn find(names: &[String], entry: &str) -> Option<usize> {
    let wanted = plain(entry);
    if wanted.is_empty() {
        return None;
    }
    names
        .iter()
        .position(|name| plain(name) == wanted)
        .or_else(|| names.iter().position(|name| plain(name).contains(&wanted)))
}

/// What to open among the microphones that are plugged in.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Plan {
    /// The microphone to use
    pub first: Option<String>,
    /// The ones to fall back on, in order, if that one is muted: only those
    /// of the user's list, and the default one. Anything else may not be a
    /// microphone at all (a "stereo mix" hears the meeting, not the user).
    pub next: Vec<String>,
}

impl Choice {
    /// Whether `name` is one of those never to be used. Whole names only:
    /// "Microphone" must not rule out every microphone.
    pub fn is_never(&self, name: &str) -> bool {
        self.never.iter().any(|entry| plain(entry) == plain(name))
    }

    pub fn plan(&self, names: &[String], default: Option<&str>) -> Plan {
        let allowed: Vec<String> = names
            .iter()
            .filter(|name| !self.is_never(name))
            .cloned()
            .collect();
        let mut wanted: Vec<String> = Vec::new();
        for entry in &self.order {
            // One that an earlier entry already stands for is left out
            let left: Vec<String> = allowed
                .iter()
                .filter(|name| !wanted.contains(name))
                .cloned()
                .collect();
            if let Some(index) = find(&left, entry) {
                wanted.push(left[index].clone());
            }
        }
        if let Some(default) = default {
            let known = wanted.iter().any(|name| name == default);
            if !known && !self.is_never(default) {
                wanted.push(default.to_string());
            }
        }
        if wanted.is_empty() {
            wanted.extend(allowed.into_iter().next());
        }
        let mut wanted = wanted.into_iter();
        Plan {
            first: wanted.next(),
            next: wanted.collect(),
        }
    }

    /// Why there is no microphone to open.
    pub fn nothing_to_open(&self, names: &[String]) -> String {
        if names.is_empty() {
            "No microphone found".into()
        } else {
            "The only microphones plugged in are ones never to be used".into()
        }
    }
}

/// How the Dictation tab shows the two lists, saved or not.
#[derive(Debug, Serialize, PartialEq)]
pub struct Overview {
    order: Vec<Entry>,
    never: Vec<Entry>,
    /// Plugged in and in neither list
    others: Vec<String>,
    default: Option<String>,
    plan: Plan,
}

#[derive(Debug, Serialize, PartialEq)]
struct Entry {
    entry: String,
    /// The microphone it stands for now, if it is plugged in
    device: Option<String>,
}

pub fn overview(choice: &Choice, names: &[String], default: Option<&str>) -> Overview {
    let allowed: Vec<String> = names
        .iter()
        .filter(|name| !choice.is_never(name))
        .cloned()
        .collect();
    let order: Vec<Entry> = choice
        .order
        .iter()
        .map(|entry| Entry {
            entry: entry.clone(),
            device: find(&allowed, entry).map(|index| allowed[index].clone()),
        })
        .collect();
    let never = choice
        .never
        .iter()
        .map(|entry| Entry {
            entry: entry.clone(),
            device: names.iter().find(|n| plain(n) == plain(entry)).cloned(),
        })
        .collect();
    let listed = |name: &String| {
        choice.is_never(name) || order.iter().any(|e| e.device.as_ref() == Some(name))
    };
    Overview {
        others: names.iter().filter(|name| !listed(name)).cloned().collect(),
        default: default.map(str::to_string),
        plan: choice.plan(names, default),
        order,
        never,
    }
}

/// Whether the microphone opened last needs another one next to it.
fn needs_another(age: Duration, delivered: f32, sounding: f32) -> bool {
    if delivered == 0.0 {
        return age >= NO_AUDIO_AFTER;
    }
    // Even in a quiet room a microphone that is on delivers some noise
    sounding == 0.0 && delivered >= MUTED_AFTER
}

/// Which microphone to keep, by how many seconds of sound each one heard
/// (the preferred one first): the first that really heard something. One
/// that was unmuted at the very end has not.
fn best(heard: &[f32]) -> usize {
    let most = heard.iter().copied().fold(0.0_f32, f32::max);
    if most == 0.0 {
        return 0;
    }
    let enough = (most * 0.2).max(HEARS.min(most));
    heard.iter().position(|h| *h >= enough).unwrap_or(0)
}

/// What a dictation is recorded with at this moment.
#[derive(Debug, Clone)]
pub struct Now {
    /// What is said from here on is recorded
    pub live: bool,
    pub level: f32,
    pub seconds: f32,
    pub device: String,
    /// The preferred microphone, when it is silent and another one is used
    pub silent: Option<String>,
}

/// What a dictation was recorded with.
pub struct Heard {
    pub recording: Recording,
    pub device: String,
    /// The preferred microphone, when it was silent and another one was used
    pub silent: Option<String>,
    /// Every microphone that was opened
    pub tried: Vec<String>,
}

#[derive(Default)]
struct Shared {
    /// The microphones in use, the preferred one first
    open: Mutex<Vec<Recorder>>,
    /// The dictation is over: nothing more is opened. Set with `open` locked.
    over: AtomicBool,
    /// No other microphone is going to be opened
    settled: AtomicBool,
    live_since: Mutex<Option<Instant>>,
}

/// A dictation being recorded, with one microphone or more.
pub struct Microphones {
    shared: Arc<Shared>,
}

impl Microphones {
    /// Open the preferred microphone. Fails when none can be opened.
    pub fn start(choice: &Choice) -> Result<Microphones, String> {
        let shared = Arc::new(Shared::default());
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let (thread_shared, choice) = (shared.clone(), choice.clone());
        // Dropped on any failure below: whatever opens after that is let go of
        let microphones = Microphones { shared };
        std::thread::Builder::new()
            .name("microphones".into())
            .spawn(move || look_after(&thread_shared, &choice, &ready_tx))
            .map_err(|e| format!("Could not start the capture thread: {e}"))?;
        match ready_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => Ok(microphones),
            Ok(Err(message)) => Err(message),
            Err(_) => Err("The microphone did not start".into()),
        }
    }

    pub fn now(&self) -> Now {
        let open = self.shared.open.lock().unwrap();
        let delivering = open.iter().any(Recorder::is_live);
        let sounding = open.iter().any(|r| r.sounding() > 0.0);
        // While another microphone may still be needed, silence is not
        // enough to tell the user to go ahead
        let started = open
            .last()
            .is_some_and(|last| last.is_live() || last.age() >= NO_AUDIO_AFTER);
        let settled = self.shared.settled.load(Ordering::Relaxed);
        let live = sounding || (delivering && settled && started);
        let mut live_since = self.shared.live_since.lock().unwrap();
        if live && live_since.is_none() {
            *live_since = Some(Instant::now());
        }
        let index = in_use(&open);
        Now {
            live,
            level: open.get(index).map_or(0.0, Recorder::level),
            seconds: live_since.map_or(0.0, |since| since.elapsed().as_secs_f32()),
            device: open
                .get(index)
                .map(|r| r.device_name.clone())
                .unwrap_or_default(),
            silent: (index > 0).then(|| open[0].device_name.clone()),
        }
    }

    /// Stop, and keep what the best microphone heard. Blocks briefly.
    pub fn stop(self) -> Result<Heard, String> {
        let open = {
            let mut open = self.shared.open.lock().unwrap();
            self.shared.over.store(true, Ordering::Relaxed);
            std::mem::take(&mut *open)
        };
        let tried: Vec<String> = open.iter().map(|r| r.device_name.clone()).collect();
        // Together: each one waits for the last thing said
        let stopping: Vec<_> = open
            .into_iter()
            .map(|recorder| std::thread::spawn(move || recorder.stop()))
            .collect();
        let mut kept: Vec<(usize, Recording)> = Vec::new();
        let mut failure = None;
        for (index, thread) in stopping.into_iter().enumerate() {
            match thread.join() {
                Ok(Ok(recording)) => kept.push((index, recording)),
                Ok(Err(message)) => failure = failure.or(Some(message)),
                Err(_) => failure = failure.or(Some("The capture thread crashed".into())),
            }
        }
        if kept.is_empty() {
            return Err(failure.unwrap_or_else(|| "The capture already stopped".into()));
        }
        let heard: Vec<f32> = kept.iter().map(|(_, r)| r.voiced_seconds()).collect();
        let (index, recording) = kept.swap_remove(best(&heard));
        diag!(
            "dictation: kept microphone {} of {}",
            index + 1,
            tried.len()
        );
        Ok(Heard {
            recording,
            device: tried[index].clone(),
            silent: (index > 0).then(|| tried[0].clone()),
            tried,
        })
    }
}

impl Drop for Microphones {
    // Stopped, or cancelled: then the audio is discarded with the recorders
    fn drop(&mut self) {
        let mut open = self.shared.open.lock().unwrap();
        self.shared.over.store(true, Ordering::Relaxed);
        open.clear();
    }
}

/// The microphone that would be kept now.
fn in_use(open: &[Recorder]) -> usize {
    let voiced: Vec<f32> = open.iter().map(Recorder::voiced).collect();
    if voiced.iter().any(|v| *v > 0.0) {
        return best(&voiced);
    }
    // Nobody spoke yet: the first one that is on
    open.iter().position(|r| r.sounding() > 0.0).unwrap_or(0)
}

/// Open the preferred microphone, then watch over it until the dictation is
/// over or nothing can change any more.
fn look_after(shared: &Shared, choice: &Choice, ready: &mpsc::Sender<Result<(), String>>) {
    let (names, default) = audio::input_names();
    let plan = choice.plan(&names, default.as_deref());
    let Some(first) = plan.first else {
        let _ = ready.send(Err(choice.nothing_to_open(&names)));
        return;
    };
    // The one to blame when none opens is the one that was wanted
    let mut refusal = None;
    let mut candidates = std::iter::once(first).chain(plan.next).peekable();
    let mut opened = false;
    for name in candidates.by_ref() {
        match Recorder::open(&name) {
            Ok(recorder) => {
                opened = add(shared, recorder);
                break;
            }
            Err(message) => refusal = refusal.or(Some(message)),
        }
    }
    if candidates.peek().is_none() {
        shared.settled.store(true, Ordering::Relaxed);
    }
    if !opened {
        let _ = ready.send(Err(refusal.unwrap_or_else(|| "No microphone found".into())));
        return;
    }
    let _ = ready.send(Ok(()));

    loop {
        std::thread::sleep(LOOK_EVERY);
        let wanted = {
            let mut open = shared.open.lock().unwrap();
            if shared.over.load(Ordering::Relaxed) {
                return;
            }
            // The preferred one does hear, and has from the start: the
            // others are let go of
            let voiced: Vec<f32> = open.iter().map(Recorder::voiced).collect();
            let most = voiced.iter().copied().fold(0.0_f32, f32::max);
            if voiced[0] >= 1.0 && voiced[0] >= most * 0.8 {
                open.truncate(1);
                shared.settled.store(true, Ordering::Relaxed);
                return;
            }
            let last = open.last().expect("one is open until the end");
            needs_another(last.age(), last.delivered(), last.sounding())
        };
        if !wanted {
            continue;
        }
        // Opened without the lock: a device can take a while
        match candidates.next().map(|name| Recorder::open(&name)) {
            Some(Ok(recorder)) => {
                diag!("dictation: the microphone is silent, another one is opened next to it");
                if !add(shared, recorder) {
                    return;
                }
            }
            Some(Err(_)) => {}
            None => shared.settled.store(true, Ordering::Relaxed),
        }
        if candidates.peek().is_none() {
            shared.settled.store(true, Ordering::Relaxed);
        }
    }
}

/// Take a microphone in, unless the dictation is over.
fn add(shared: &Shared, recorder: Recorder) -> bool {
    let mut open = shared.open.lock().unwrap();
    if shared.over.load(Ordering::Relaxed) {
        return false;
    }
    open.push(recorder);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const H1: &str = "Microphone (HiDock H1)";
    const P1: &str = "Microphone (2- HiDock P1)";
    const LAPTOP: &str = "Microphone Array (Intel Smart Sound Technology)";
    const DOCK: &str = "Microphone (Realtek USB Audio)";

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn choice(order: &[&str], never: &[&str]) -> Choice {
        Choice {
            order: list(order),
            never: list(never),
        }
    }

    fn first(choice: &Choice, names: &[&str], default: &str) -> Option<String> {
        choice.plan(&list(names), Some(default)).first
    }

    #[test]
    fn one_list_serves_home_and_the_office() {
        let mine = choice(&["HiDock", LAPTOP], &[DOCK]);
        // At home, with the H1
        assert_eq!(first(&mine, &[LAPTOP, H1], LAPTOP).as_deref(), Some(H1));
        // At the office with the P1, the docking station being the default
        assert_eq!(first(&mine, &[DOCK, LAPTOP, P1], DOCK).as_deref(), Some(P1));
        // At the office without it
        assert_eq!(first(&mine, &[DOCK, LAPTOP], DOCK).as_deref(), Some(LAPTOP));
    }

    #[test]
    fn a_microphone_never_to_be_used_is_not_used_even_alone() {
        let mine = choice(&["Microphone"], &[DOCK]);
        let plan = mine.plan(&list(&[DOCK]), Some(DOCK));
        assert_eq!(plan, Plan::default());
        assert!(mine.nothing_to_open(&list(&[DOCK])).contains("never"));
        assert_eq!(mine.nothing_to_open(&[]), "No microphone found");
        // Not listed either: the other one there is
        let nothing_listed = choice(&[], &[DOCK]);
        assert_eq!(
            first(&nothing_listed, &[DOCK, LAPTOP], DOCK).as_deref(),
            Some(LAPTOP)
        );
    }

    #[test]
    fn without_a_list_the_default_one_is_used_alone() {
        let plan = Choice::default().plan(&list(&[H1, LAPTOP]), Some(LAPTOP));
        assert_eq!(plan.first.as_deref(), Some(LAPTOP));
        assert!(plan.next.is_empty(), "no other microphone was asked for");
        // The system lists nothing but has a default one
        let plan = Choice::default().plan(&[], Some(LAPTOP));
        assert_eq!(plan.first.as_deref(), Some(LAPTOP));
    }

    #[test]
    fn a_muted_microphone_is_followed_by_the_next_of_the_list() {
        let mine = choice(&["HiDock", LAPTOP], &[DOCK]);
        let names = list(&["Stereo Mix (Realtek)", DOCK, LAPTOP, P1]);
        let plan = mine.plan(&names, Some(P1));
        assert_eq!(plan.first.as_deref(), Some(P1));
        // Neither the docking station nor what the computer plays
        assert_eq!(plan.next, list(&[LAPTOP]));
    }

    #[test]
    fn a_device_is_known_again_on_another_usb_port() {
        let names = list(&["Microphone (3- HiDock H1)"]);
        assert_eq!(find(&names, H1), Some(0));
        assert_eq!(plain("Microphone (12- HiDock H1)"), plain(H1));
        assert!(choice(&[], &["Microphone (2- Realtek USB Audio)"]).is_never(DOCK));
        // A number that belongs to the name stays
        assert_ne!(
            plain("Microphone (4K Webcam)"),
            plain("Microphone (Webcam)")
        );
    }

    #[test]
    fn the_whole_name_wins_over_a_part_of_one() {
        let names = list(&["Microphone Array", "Microphone"]);
        assert_eq!(find(&names, "microphone"), Some(1));
        assert_eq!(find(&names, "array"), Some(0));
        assert_eq!(find(&names, " "), None);
        assert!(!choice(&[], &["Microphone"]).is_never("Microphone Array"));
    }

    #[test]
    fn the_same_device_is_not_opened_twice() {
        let mine = choice(&[H1, "HiDock"], &[]);
        let plan = mine.plan(&list(&[P1, H1]), Some(H1));
        assert_eq!(plan.first.as_deref(), Some(H1));
        assert_eq!(plan.next, list(&[P1]), "the other HiDock, once");
        let plan = mine.plan(&list(&[H1]), Some(H1));
        assert!(plan.next.is_empty());
    }

    #[test]
    fn the_overview_sorts_what_is_plugged_in() {
        let mine = choice(&["HiDock", LAPTOP], &[DOCK, H1]);
        let view = overview(&mine, &list(&[DOCK, P1, "Webcam"]), Some(DOCK));
        assert_eq!(view.order[0].device.as_deref(), Some(P1));
        assert_eq!(view.order[1].device, None, "not plugged in");
        assert_eq!(view.never[0].device.as_deref(), Some(DOCK));
        assert_eq!(view.never[1].device, None);
        assert_eq!(view.others, list(&["Webcam"]));
        assert_eq!(view.plan.first.as_deref(), Some(P1));
    }

    #[test]
    fn only_silence_asks_for_another_microphone() {
        let ms = Duration::from_millis;
        assert!(!needs_another(ms(200), 0.1, 0.0), "too early to tell");
        assert!(needs_another(ms(400), 0.3, 0.0), "zeros: muted");
        assert!(!needs_another(ms(9_000), 8.9, 0.01), "a quiet room");
        assert!(!needs_another(ms(500), 0.0, 0.0), "still starting");
        assert!(needs_another(ms(800), 0.0, 0.0), "never started");
    }

    #[test]
    fn the_preferred_microphone_is_kept_when_it_heard_the_user() {
        assert_eq!(best(&[4.0]), 0);
        assert_eq!(best(&[0.0, 0.0]), 0);
        assert_eq!(best(&[0.0, 5.0]), 1, "muted");
        // The other one also hears the room
        assert_eq!(best(&[3.0, 10.0]), 0);
        // Unmuted for the last word, or a click
        assert_eq!(best(&[0.5, 10.0]), 1);
        assert_eq!(best(&[0.05, 1.0]), 1);
        assert_eq!(best(&[0.0, 0.0, 2.0]), 2);
        // A very short dictation
        assert_eq!(best(&[0.2, 0.2]), 0);
    }
}
