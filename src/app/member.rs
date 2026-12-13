use super::*;
use crate::cloud::{self, Mode, Session};

#[derive(Default)]
pub struct Member {
    pub session: Option<Session>,
    pub password: bool,
    pub show_password: bool,
    pub other: Vec<u16>,
    pub seed: bool,
    pub message: &'static str,
    login: Option<Receiver<Result<cloud::Opened, &'static str>>>,
    update: Option<Receiver<cloud::Updated>>,
    next: f32,
    check: f32,
}
impl Member {
    pub fn load(preview: bool) -> Self {
        let mut session = if preview {
            None
        } else {
            Session::restore().ok()
        };
        profiles::select_workspace(session.as_ref().map(|m| m.path.clone()));
        if session.is_some() && Settings::load().is_err() {
            // Never recreate an unreadable signed-in profile with placeholder accounts.
            profiles::select_workspace(None);
            session = None;
        }
        Self {
            session,
            seed: true,
            ..Self::default()
        }
    }
    pub fn opening(&self) -> bool {
        self.login.is_some()
    }
    pub fn busy(&self) -> bool {
        self.opening() || self.update.is_some()
    }
    pub fn field<'a>(&'a self, edit: &'a [u16], password: bool) -> &'a [u16] {
        if self.password == password {
            edit
        } else {
            &self.other
        }
    }
}

pub fn clear_form(s: &mut State) {
    if s.view != View::Section(5) {
        return;
    }
    s.edit.fill(0);
    s.edit.clear();
    s.member.other.fill(0);
    s.member.other.clear();
    s.member.password = false;
    s.member.show_password = false;
    s.caret = 0;
    s.selected = false;
    s.edit_focus = false;
}
pub fn start_form(s: &mut State) {
    clear_form(s);
    s.focus = Action::Email;
    s.edit_focus = true;
}
pub fn place_caret(s: &mut State, action: Action, x: f32) {
    if !matches!(action, Action::Email | Action::Password) || !s.edit_focus {
        return;
    }
    if let Some((_, stops)) = s.mem.field_carets.iter().find(|(a, _)| *a == action) {
        if let Some((position, _)) = stops.iter().min_by(|(_, a), (_, b)| (x - a).abs().total_cmp(&(x - b).abs())) {
            s.caret = (*position).min(s.edit.len());
            s.selected = false;
            s.blink = 0;
            s.dirty = true;
        }
    }
}
fn select(s: &mut State, session: Option<Session>, settings: Settings) {
    clear_form(s);
    profiles::select_workspace(session.as_ref().map(|m| m.path.clone()));
    s.member = Member {
        session,
        seed: true,
        next: s.now() + 300.,
        ..Member::default()
    };
    s.settings = settings;
    if s.settings.language_unset {
        s.settings.language = system_language();
    }
    s.snoozed.clear();
    s.alerted.clear();
    s.auto_due = None;
    s.retry_codex = None;
    s.handoff_copied = false;
    s.handoff_ready = false;
    s.handoff_folders.clear();
    s.handoff_rx = None;
    s.handoff_since = None;
    s.backup = None;
    s.status.clear();
    s.toast_until = 0.;
    s.previous = None;
    s.transition = 1.;
    s.focus = Action::None;
    s.mem = Mem::default();
    s.in_tray = false;
    s.view = if s.open { View::Section(5) } else { View::Home };
    reset_accounts(s);
    apply_system(s);
}
fn reset_accounts(s: &mut State) {
    s.previous = None;
    s.transition = 1.;
    s.focus = Action::None;
    s.alerted.clear();
    s.snoozed.clear();
    s.sync = None;
    s.generation += 1;
    s.sync_next = 0.;
    s.polls.clear();
    s.active = None;
    s.ring_session = None;
    s.ring_weekly = None;
    s.usage_errors.clear();
    s.tray_key.clear();
    s.mem.reset_scroll(0);
    refresh_slots(s);
    s.dirty = true;
}
pub fn action(s: &mut State, a: Action) {
    if s.view != View::Section(5) || s.member.busy() {
        return;
    }
    if s.worker.is_some() || s.picking {
        s.member.message = "Wait for the current action";
        return;
    }
    match a {
        Action::ShowPassword if s.member.session.is_none() => {
            s.member.show_password = !s.member.show_password;
        }
        Action::Password | Action::Email if s.member.session.is_none() => {
            if s.member.password != (a == Action::Password) {
                std::mem::swap(&mut s.edit, &mut s.member.other);
                s.member.password = a == Action::Password;
            }
            s.edit_focus = true;
            s.selected = false;
            s.caret = s.edit.len();
            s.focus = a;
        }
        Action::UseLocalNames => s.member.seed = !s.member.seed,
        Action::SignOut if s.member.session.is_some() => {
            profiles::select_workspace(None);
            let guest = Settings::load();
            profiles::select_workspace(s.member.session.as_ref().map(|m| m.path.clone()));
            if let Ok(guest) = guest {
                if Session::forget().is_ok() {
                    select(s, None, guest);
                    start_form(s);
                    return;
                }
            }
            s.member.message = "Could not open the local profile.";
        }
        _ if !s.network_allowed => s.member.message = "Sign-in requires network access.",
        Action::Register | Action::SignIn if s.member.session.is_none() => {
            let email = String::from_utf16_lossy(s.member.field(&s.edit, false))
                .trim()
                .to_ascii_lowercase();
            if let Err(e) = cloud::validate(&email, s.member.field(&s.edit, true)) {
                s.member.message = e;
                return;
            }
            let mut empty = Settings::default();
            empty.accounts.clear();
            empty.language = s.settings.language;
            if s.member.seed {
                if cloud::prepare(&mut s.settings).is_err() || s.settings.save().is_err() {
                    s.member.message = "Could not save your preferences";
                    return;
                }
            }
            let seed = match cloud::seed(if s.member.seed { &s.settings } else { &empty }) {
                Ok(v) => v,
                Err(e) => {
                    s.member.message = e;
                    return;
                }
            };
            let pass = s.member.field(&s.edit, true).to_vec();
            clear_form(s);
            s.edit = email.encode_utf16().collect();
            s.caret = s.edit.len();
            let (tx, rx) = mpsc::channel();
            s.member.message = cloud::BUSY;
            s.member.login = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(cloud::login(email, pass, a == Action::Register, seed));
            });
        }
        Action::KeepDevice => run(s, Mode::KeepDevice, true),
        Action::KeepCloud => run(s, Mode::KeepCloud, false),
        Action::SyncNow => run(s, Mode::Auto, true),
        Action::SyncSignIns => {
            s.settings.cloud_sessions = !s.settings.cloud_sessions;
            s.settings.cloud_sessions_stamp.clear();
            s.settings.cloud_sessions_rev = 0;
            s.settings.cloud_sessions_at = 0;
            if s.settings.save().is_err() {
                s.member.message = "Could not save your preferences";
            } else {
                s.member.message = "";
                if s.settings.cloud_sessions {
                    run(s, Mode::Auto, true);
                }
            }
        }
        Action::SyncBrowserSessions => {
            s.settings.cloud_browser_sessions = !s.settings.cloud_browser_sessions;
            if s.settings.save().is_err() { s.member.message = "Could not save your preferences"; }
            else if s.settings.cloud_browser_sessions { run(s, Mode::Auto, true); }
        }
        _ => {}
    }
}
fn run(s: &mut State, mode: Mode, full: bool) {
    let Some(session) = s.member.session.clone() else {
        return;
    };
    if cloud::prepare(&mut s.settings).is_err() || s.settings.save().is_err() {
        s.member.message = "Could not save your preferences";
        s.member.next = s.now() + 300.;
        return;
    }
    let settings = s.settings.clone();
    let (tx, rx) = mpsc::channel();
    s.member.update = Some(rx);
    s.member.message = cloud::BUSY;
    s.dirty = true;
    profiles::spawn_worker(move || {
        let _ = tx.send(cloud::update(session, settings, mode, full));
    });
}
pub fn after_transfer(s: &mut State) {
    if s.member.session.is_some() && !s.member.busy() {
        run(s, Mode::Auto, true);
    }
}
fn ready(s: &State) -> bool {
    s.worker.is_none()
        && s.transfer_rx.is_none()
        && !s.picking
        && !s.drag
        && s.down.is_none()
        && s.slider_drag.is_none()
        && matches!(s.view, View::Home | View::Section(4) | View::Section(5))
        && !s.settings.accounts.iter().any(|a| a.draft)
}
pub fn tick(s: &mut State) {
    if s.preview || !s.network_allowed {
        return;
    }
    if let Some(rx) = &s.member.login {
        if s.worker.is_some() || s.picking || s.down.is_some() {
            return;
        }
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            _ => Err("Could not open the local profile."),
        };
        s.member.login = None;
        match result {
            Ok(opened) => {
                if let Err(e) = opened.session.remember() {
                    s.member.message = e
                } else {
                    select(s, Some(opened.session), opened.settings);
                    s.member.message = opened.message;
                }
            }
            Err(e) => {
                s.member.message = e;
                if s.view == View::Section(5) {
                    action(s, Action::Password);
                }
            }
        }
        s.dirty = true;
        return;
    }
    if s.member.session.is_none() || !ready(s) {
        return;
    }
    let t = s.now();
    if let Some(rx) = &s.member.update {
        let update = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            _ => {
                s.member.update = None;
                s.member.message = "Sync unavailable. Your local changes are safe.";
                s.member.next = t + 300.;
                s.dirty = true;
                return;
            }
        };
        s.member.update = None;
        s.member.next = t + 300.;
        s.member.check = t + 10.;
        let installed = update.installed;
        let notice = update.notice;
        s.member.session = Some(update.session);
        let result = update.result.and_then(|settings| {
            let current = cloud::snapshot(&s.settings);
            if current != update.sent && settings.cloud_base != update.sent {
                // Local edits during a pull are compared with the old base next time.
                return Err(cloud::CONFLICT);
            }
            if settings.cloud_base != current && current == update.sent {
                cloud::apply(&mut s.settings, &settings.cloud_base)?;
                reset_accounts(s);
            }
            s.settings.cloud_base = settings.cloud_base;
            s.settings.cloud_sessions_stamp = settings.cloud_sessions_stamp;
            s.settings.cloud_sessions_rev = settings.cloud_sessions_rev;
            s.settings.cloud_sessions_at = settings.cloud_sessions_at;
            s.settings
                .save()
                .map_err(|_| "Could not save your preferences")?;
            s.member.session.as_ref().unwrap().remember()?;
            Ok(())
        });
        s.member.message = match result {
            Err(e) => e,
            Ok(()) if installed => {
                reset_accounts(s);
                if notice.is_empty() { cloud::SIGNINS } else { notice }
            }
            Ok(()) if !notice.is_empty() => notice,
            Ok(()) => cloud::SYNCED,
        };
        s.dirty = true;
    } else if t >= s.member.check {
        s.member.check = t + 5.;
        if !matches!(s.member.message, cloud::CONFLICT | cloud::BROWSER_CONFLICT | cloud::LINKED)
            && (t >= s.member.next
                || s.member.message == cloud::SYNCED
                    && cloud::snapshot(&s.settings) != s.settings.cloud_base
                || cloud::browsers_changed(&s.settings))
        {
            run(s, Mode::Auto, false);
        }
    }
}
