//! Rendering (Ratatui TestBackend) and interaction tests without a terminal.
use super::*;
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyEventState, MouseEvent},
};

fn app() -> std::result::Result<(tempfile::TempDir, App, Receiver<Msg>), Box<dyn std::error::Error>>
{
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let (tx, rx) = sync_channel(QUEUE);
    let mut app = App::new(paths, Theme::new(theme::ThemeName::Dark, false), tx)?;
    // Most tests exercise workspace screens; Home tests set the route.
    app.route = nav::Route::Workspace;
    app.tasks_all = true;
    Ok((t, app, rx))
}
/// Run pending background results into the app (bounded wait).
fn settle(app: &mut App, rx: &Receiver<Msg>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.running_tasks() > 0 && Instant::now() < deadline {
        if let Ok(m) = rx.recv_timeout(Duration::from_millis(50)) {
            app.handle(m);
        }
    }
    while let Ok(m) = rx.try_recv() {
        app.handle(m);
    }
}
fn key(app: &mut App, code: KeyCode) {
    app.handle(Msg::Input(Event::Key(KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })));
}
fn text(app: &mut App, s: &str) {
    for c in s.chars() {
        key(app, KeyCode::Char(c));
    }
}
fn render(
    app: &mut App,
    w: u16,
    h: u16,
) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let mut term = Terminal::new(TestBackend::new(w, h))?;
    term.draw(|f| draw::draw(f, app))?;
    let buf = term.backend().buffer().clone();
    let mut out = String::new();
    for y in 0..h {
        let mut x = 0;
        while x < w {
            let sym = buf[(x, y)].symbol();
            out.push_str(sym);
            // A wide glyph occupies the next cell too.
            x += u16::try_from(ratatui::text::Span::raw(sym).width().max(1)).unwrap_or(1);
        }
        out.push('\n');
    }
    Ok(out)
}
/// Open the workspace of `id` from Home (as Enter on Home does).
fn open(app: &mut App, id: &str) {
    app.enter_workspace(id);
}
fn store(
    app: &App,
) -> std::result::Result<tui_mc_core::instances::InstanceStore, Box<dyn std::error::Error>> {
    Ok(work::store(&app.paths)?)
}

#[test]
fn fit_counts_display_width() {
    assert_eq!(draw::fit("abc", 5), "abc  ");
    assert_eq!(draw::fit("世界世界", 5), "世界…");
    assert_eq!(
        ratatui::text::Span::raw(draw::fit("世界世界abc", 6)).width(),
        6
    );
    assert_eq!(draw::fit("abcdef", 4), "abc…");
}

#[test]
fn empty_state_header_and_every_screen_render_at_many_sizes()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    let screen = render(&mut app, 120, 32)?;
    assert!(screen.contains("Your instances"), "{screen}");
    assert!(
        screen.contains("No instances yet: create your first one"),
        "{screen}"
    );
    assert!(screen.contains("+ Create instance"), "{screen}");
    assert!(
        screen.contains("Login and launching are disabled"),
        "{screen}"
    );
    for route in [
        nav::Route::Home,
        nav::Route::Create,
        nav::Route::Settings,
        nav::Route::About,
        nav::Route::Tasks,
    ] {
        app.route = route;
        for c in 0..settings_ui::CATEGORIES.len() {
            app.settings.category = c;
            for (w, h) in [(160, 48), (80, 24), (40, 10), (1, 1)] {
                render(&mut app, w, h)?;
            }
        }
        for m in 0..create::METHODS.len() {
            app.create.method = m;
            for (w, h) in [(160, 48), (80, 24), (40, 10)] {
                render(&mut app, w, h)?;
            }
        }
    }
    app.current = Some("missing".into());
    app.route = nav::Route::Workspace;
    for tab in Tab::ALL {
        app.tab = tab;
        for (w, h) in [
            (160, 48),
            (100, 30),
            (80, 24),
            (60, 16),
            (40, 10),
            (20, 5),
            (1, 1),
        ] {
            render(&mut app, w, h)?; // must never panic, at any size
        }
    }
    app.route = nav::Route::Home;
    assert!(render(&mut app, 30, 8)?.contains("Terminal too small"));
    app.help = true;
    assert!(render(&mut app, 100, 30)?.contains("Keyboard shortcuts"));
    Ok(())
}

#[test]
fn instance_list_details_rename_duplicate_and_typed_delete()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("alpha", Some("Alpha 世界"), "1.20.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "alpha");
    let screen = render(&mut app, 120, 30)?;
    assert!(
        screen.contains("Alpha 世界") && screen.contains("not prepared"),
        "{screen}"
    );
    assert!(screen.contains("login disabled"), "{screen}");
    // Rename through the input dialog (Unicode input).
    key(&mut app, KeyCode::Char('R'));
    for _ in 0..20 {
        key(&mut app, KeyCode::Backspace);
    }
    text(&mut app, "Βήτα");
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert_eq!(s.get("alpha")?.name, "Βήτα");
    // Duplicate.
    key(&mut app, KeyCode::Char('D'));
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert!(s.get("alpha-copy").is_ok());
    // Delete needs the exact identifier typed; a mismatch keeps it.
    open(&mut app, "alpha-copy");
    let sel = app.selected_instance().map(|i| i.id.clone()).ok_or("sel")?;
    key(&mut app, KeyCode::Char('x'));
    text(&mut app, "wrong");
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert!(s.get(&sel).is_ok());
    key(&mut app, KeyCode::Char('x'));
    text(&mut app, &sel);
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert!(s.get(&sel).is_err(), "deleted after typed confirmation");
    assert_eq!(
        app.route,
        nav::Route::Home,
        "a deleted workspace returns Home"
    );
    assert!(app.current.is_none());
    open(&mut app, "alpha");
    // Launch is explained, never attempted.
    key(&mut app, KeyCode::Char('L'));
    assert!(matches!(app.dialog, Some(Dialog::Message { .. })));
    assert!(render(&mut app, 100, 30)?.contains("no offline or guest mode"));
    Ok(())
}

#[test]
fn text_fields_capture_global_shortcuts_and_search_is_debounced()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Char('3'));
    assert_eq!(app.tab, Tab::Browse);
    key(&mut app, KeyCode::Char('/'));
    text(&mut app, "q1?t");
    assert!(!app.quit && !app.help, "q and ? were typed, not executed");
    assert_eq!(
        app.tab,
        Tab::Browse,
        "digits do not switch screens while typing"
    );
    assert_eq!(app.browse.query.text(), "q1?t");
    assert!(
        app.browse.due.is_some(),
        "search is scheduled after a debounce, not sent per key"
    );
    let before = app.browse.seq;
    key(&mut app, KeyCode::Char('x'));
    assert_eq!(app.browse.seq, before, "no request while typing");
    key(&mut app, KeyCode::Esc);
    assert!(!app.browse.typing);
    Ok(())
}

#[test]
fn mouse_selects_rows_and_tabs_and_wheel_scrolls()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    for i in 0..30 {
        s.create(&s.plan(&format!("i{i:02}"), None, "1.20.1")?)?;
    }
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    let click = |app: &mut App, x: u16, y: u16| {
        app.handle(Msg::Input(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        })))
    };
    // Home rows map to entries in every density (1 / 2 / 3 rows each).
    for density in theme::Density::ALL {
        app.theme.density = density;
        app.home_nav = ListNav::default();
        render(&mut app, 120, 40)?;
        let (rect, pos) = *app.hit.home.get(2).ok_or("third row")?;
        assert_eq!(pos, 2);
        assert_eq!(rect.height, density.rows(), "{density:?}");
        click(&mut app, rect.x + 2, rect.y + rect.height - 1);
        assert_eq!(app.home_nav.selected, 2, "{density:?}: a click selects");
        assert_eq!(app.route, nav::Route::Home, "one click never opens");
    }
    app.theme.density = theme::Density::Comfortable;
    render(&mut app, 120, 30)?;
    let first = app.hit.home.first().ok_or("row")?.0;
    for _ in 0..40 {
        app.handle(Msg::Input(Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: first.x,
            row: first.y,
            modifiers: KeyModifiers::NONE,
        })));
    }
    assert_eq!(
        app.home_nav.selected, 30,
        "wheel scrolling is clamped (30 + Create)"
    );
    let screen = render(&mut app, 120, 30)?;
    assert!(
        screen.contains("+ Create instance"),
        "the last entry scrolled into view"
    );
    // Clicking the selected row again opens it.
    key(&mut app, KeyCode::Home);
    render(&mut app, 120, 30)?;
    let (rect, _) = *app.hit.home.first().ok_or("row")?;
    click(&mut app, rect.x + 2, rect.y);
    assert_eq!(app.route, nav::Route::Workspace);
    assert_eq!(app.current.as_deref(), Some("i00"));
    // Clicking a sidebar entry switches screens.
    render(&mut app, 120, 30)?;
    let (rect, _) = *app
        .hit
        .entries
        .iter()
        .find(|(_, i)| nav::ENTRIES[*i].tab == Tab::Tasks)
        .ok_or("entry")?;
    click(&mut app, rect.x + 1, rect.y);
    assert_eq!(app.tab, Tab::Tasks);
    Ok(())
}

#[test]
fn quitting_with_running_work_asks_first_and_background_tasks_keep_ui_responsive()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    settle(&mut app, &rx);
    app.spawn("Slow task", None, true, false, |_, _, c| async move {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(30)) => Ok(Output::Done("finished".into())),
            () = c.cancelled() => Err(Error::Cancelled),
        }
    });
    // The UI handles input immediately while the task runs.
    let t0 = Instant::now();
    key(&mut app, KeyCode::Char('9'));
    render(&mut app, 120, 30)?;
    assert!(t0.elapsed() < Duration::from_millis(500));
    assert_eq!(app.tab, Tab::Tasks);
    key(&mut app, KeyCode::Char('q'));
    assert!(
        !app.quit && matches!(app.dialog, Some(Dialog::Confirm { .. })),
        "running tasks need confirmation"
    );
    key(&mut app, KeyCode::Char('n'));
    key(&mut app, KeyCode::Char('c'));
    settle(&mut app, &rx);
    assert!(
        matches!(
            app.tasks.back().map(|t| &t.state),
            Some(TaskState::Cancelled)
        ),
        "cancellation reaches the task"
    );
    key(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
    Ok(())
}

#[test]
fn shader_editor_flow_never_writes_until_applied()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("sh", None, "1.20.1")?)?;
    let sp = t
        .path()
        .join("root/data/instances/sh/minecraft/shaderpacks/Pack/shaders");
    std::fs::create_dir_all(&sp)?;
    std::fs::write(
        sp.join("final.fsh"),
        "#define FRAGMENT_SHADER\n#ifdef FRAGMENT_SHADER\n#endif\n#define QUALITY 2 // [1 2 3]\n#define BLOOM\n#ifdef BLOOM\n#endif\n",
    )?;
    std::fs::write(
        sp.join("shaders.properties"),
        "screen=QUALITY BLOOM\nsliders=QUALITY\n",
    )?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "sh");
    key(&mut app, KeyCode::Char('4'));
    settle(&mut app, &rx);
    assert!(render(&mut app, 120, 30)?.contains("Pack"));
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert!(app.editor.is_some());
    key(&mut app, KeyCode::Right); // QUALITY 2 → 3
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter); // BLOOM off
    let txt = t
        .path()
        .join("root/data/instances/sh/minecraft/shaderpacks/Pack.txt");
    assert!(!txt.exists(), "staging only");
    let screen = render(&mut app, 120, 30)?;
    assert!(
        screen.contains("staged") && screen.contains("2 unsaved"),
        "{screen}"
    );
    // Leaving with unsaved changes asks first.
    key(&mut app, KeyCode::Esc);
    assert!(matches!(app.dialog, Some(Dialog::Leave { .. })));
    assert!(render(&mut app, 120, 30)?.contains("a apply · d discard"));
    key(&mut app, KeyCode::Esc);
    assert!(
        app.editor.as_ref().is_some_and(|e| e.staged_count() == 2),
        "staying keeps the staged changes"
    );
    // Internal macros are read-only (group at the end of the main screen).
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Right);
    assert!(
        app.notes
            .back()
            .is_some_and(|n| n.text.contains("read-only"))
    );
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('a'));
    key(&mut app, KeyCode::Char('y'));
    settle(&mut app, &rx);
    let written = std::fs::read_to_string(&txt)?;
    assert!(
        written.contains("QUALITY=3") && written.contains("BLOOM=false"),
        "{written}"
    );
    assert!(!app.editor.as_ref().is_some_and(|e| e.dirty()));
    // Staged again, then Escape towards Home: asked first; d discards (the
    // file keeps the applied values), and the next Escape reaches Home.
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Right);
    assert!(app.editor.as_ref().is_some_and(|e| e.dirty()));
    key(&mut app, KeyCode::Esc);
    assert!(matches!(app.dialog, Some(Dialog::Leave { .. })));
    key(&mut app, KeyCode::Char('d'));
    assert!(app.editor.is_none());
    assert_eq!(app.route, nav::Route::Workspace);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    assert_eq!(
        std::fs::read_to_string(&txt)?,
        written,
        "discard wrote nothing"
    );
    Ok(())
}

fn hit(id: &str, title: &str) -> tui_mc_core::modrinth::ProjectSummary {
    serde_json::from_value(serde_json::json!({
        "project_id": id, "slug": title.to_lowercase(), "title": title, "project_type": "mod"
    }))
    .unwrap_or_else(|_| unreachable!("valid summary"))
}

/// dev.8: Space selects without any task or download, selections persist
/// across new results, pages and screens, and belong to their instance.
#[test]
fn space_selects_without_downloading_and_selection_persists()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("fab", None, "1.21.1")?)?;
    s.create(&s.plan("other", None, "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "fab");
    key(&mut app, KeyCode::Char('3'));
    settle(&mut app, &rx);
    let started = app.next_task;
    app.browse.hits = vec![
        hit("AANobbMI", "Sodium"),
        hit("gvQqBUqZ", "Lithium"),
        hit("YL57xq9U", "Iris"),
    ];
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(
        app.next_task, started,
        "selecting never starts work (no download)"
    );
    assert_eq!(app.selection.count("fab"), 2);
    let screen = render(&mut app, 140, 30)?;
    assert!(screen.contains("2 selected for fab"), "{screen}");
    assert!(
        screen.contains("Selection (2)"),
        "persistent count in the menu: {screen}"
    );
    // New results (another query/page) keep the selection.
    app.browse.hits = vec![hit("P7dR8mSH", "Fabric API")];
    app.browse.nav = ListNav::default();
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(app.selection.count("fab"), 3);
    // Space again deselects; duplicates are impossible.
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(app.selection.count("fab"), 3);
    // "Select all visible" needs the compatibility filter on.
    app.browse.use_instance = false;
    key(&mut app, KeyCode::Char('a'));
    assert_eq!(app.selection.count("fab"), 3);
    // Home and another instance: still there; the other instance has none.
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home, "Esc returns Home");
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert_eq!(
        app.selected_instance().map(|i| i.id.as_str()),
        Some("other")
    );
    key(&mut app, KeyCode::Char('0'));
    assert_eq!(app.tab, Tab::Queue);
    assert!(render(&mut app, 140, 30)?.contains("Nothing selected"));
    // Back to fab through Home: its selection is still there.
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('0'));
    settle(&mut app, &rx);
    let screen = render(&mut app, 140, 30)?;
    assert!(
        screen.contains("Sodium") && screen.contains("Fabric API") && screen.contains("newest in"),
        "{screen}"
    );
    // Remove one, then clear all (confirmed).
    key(&mut app, KeyCode::Char('x'));
    assert_eq!(app.selection.count("fab"), 2);
    key(&mut app, KeyCode::Char('C'));
    assert!(matches!(app.dialog, Some(Dialog::Confirm { .. })));
    key(&mut app, KeyCode::Char('y'));
    assert_eq!(app.selection.count("fab"), 0);
    Ok(())
}

/// A failed batch keeps the selection; a background result never replaces
/// the dialog the user is in (a stray `y` cannot confirm an unseen plan).
#[test]
fn failed_batches_keep_the_selection_and_results_never_steal_dialogs()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("fab", None, "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "fab");
    app.selection.add(
        "fab",
        selection::QueueItem {
            project_id: "X".into(),
            slug: "x".into(),
            title: "X".into(),
            kind: ContentKind::Mod,
            version: None,
            added: 0,
            stale: None,
        },
    )?;
    let id = app.next_task;
    app.tasks.push_back(Task {
        id,
        title: "Plan batch of 1 for fab".into(),
        instance: None,
        state: TaskState::Running,
        started: Instant::now(),
        ended: None,
        progress: None,
        cancel: Cancellation::default(),
        silent: false,
        resume: None,
        details: Vec::new(),
        started_ms: 0,
        changes: 0,
        applied: Vec::new(),
        kind: TaskKind::PlanBatch,
        resumed: false,
    });
    app.next_task += 1;
    app.batch_busy = Some("fab".into());
    app.batch_task = Some(id);
    app.handle(Msg::Done(
        id,
        Err(tui_mc_core::Error::Invalid("conflict".into())),
    ));
    assert_eq!(app.selection.count("fab"), 1, "kept after failure");
    assert!(app.batch_busy.is_none() && app.batch_task.is_none());
    // The real error is shown in a dialog (not hidden behind a generic
    // notice), with the selection and what to do; Tasks keeps it.
    match &app.dialog {
        Some(Dialog::Message { title, body }) => {
            assert!(title.contains("not planned"), "{title}");
            let text = body.join("\n");
            assert!(text.contains("Error: invalid input: conflict"), "{text}");
            assert!(text.contains("X (x) · newest in the channel"), "{text}");
            assert!(text.contains("The selection is kept"), "{text}");
        }
        _ => return Err("batch failure dialog".into()),
    }
    let failed = app.tasks.iter().find(|t| t.id == id).ok_or("task")?;
    assert!(failed.details.iter().any(|l| l.starts_with("Problem:")));
    key(&mut app, KeyCode::Esc);
    // Error history: Enter on the failed task in Tasks shows it again.
    let pos = app.tasks.iter().position(|t| t.id == id).ok_or("pos")?;
    app.tab = Tab::Tasks;
    app.focus = Focus::Main;
    app.task_nav.selected = app.tasks.len() - 1 - pos;
    key(&mut app, KeyCode::Enter);
    match &app.dialog {
        Some(Dialog::Message { title, body }) => {
            assert_eq!(title, "Task details");
            let text = body.join("\n");
            assert!(
                text.contains("Failed: invalid input: conflict") && text.contains("Problem:"),
                "{text}"
            );
        }
        _ => return Err("task details".into()),
    }
    key(&mut app, KeyCode::Esc);
    // Declining the batch review releases the batch too (dev.9 review #1).
    app.batch_busy = Some("fab".into());
    app.show(Dialog::Review(Box::new(review::Review::new(
        work::BatchOutcome {
            instance: "fab".into(),
            ids: vec!["X".into()],
            plans: vec![],
            conflicts: vec![],
            policy: ChannelPolicy::PreferRelease,
        },
    ))));
    key(&mut app, KeyCode::Esc);
    assert!(app.batch_busy.is_none(), "declined: not stuck busy");
    // While busy, the selection is frozen.
    app.batch_busy = Some("fab".into());
    app.tab = Tab::Queue;
    app.focus = Focus::Main;
    key(&mut app, KeyCode::Char('x'));
    assert_eq!(app.selection.count("fab"), 1, "frozen while its batch runs");
    app.batch_busy = None;
    // Input dialog open; a plan arrives; typing 'y' must not apply it.
    app.input("Rename", "New name", "", InputFor::Rename("fab".into()));
    let plan_task = app.next_task;
    app.tasks.push_back(Task {
        id: plan_task,
        title: "Plan".into(),
        instance: None,
        state: TaskState::Running,
        started: Instant::now(),
        ended: None,
        progress: None,
        cancel: Cancellation::default(),
        silent: false,
        resume: None,
        details: Vec::new(),
        started_ms: 0,
        changes: 0,
        applied: Vec::new(),
        kind: TaskKind::Other,
        resumed: false,
    });
    app.next_task += 1;
    let empty_plan = Plan {
        kind: ContentKind::Mod,
        instance: "fab".into(),
        target: tui_mc_core::content::Target {
            minecraft: "1.21.1".into(),
            loader: None,
            loaders: vec!["fabric".into()],
        },
        channel: ChannelPolicy::Release,
        items: vec![],
        optional: vec![],
        notes: vec![],
        up_to_date: vec![],
        skipped_pinned: vec![],
        already_installed: vec!["X 1.0".into()],
        download_files: 0,
        download_bytes: 0,
        approved: None,
        cache_hits: 0,
    };
    app.handle(Msg::Done(
        plan_task,
        Ok(Output::Batch(Box::new(work::BatchOutcome {
            instance: "fab".into(),
            ids: vec!["X".into()],
            plans: vec![empty_plan],
            conflicts: vec![],
            policy: ChannelPolicy::PreferRelease,
        }))),
    ));
    assert!(
        matches!(app.dialog, Some(Dialog::Input { .. })),
        "the input dialog stays"
    );
    key(&mut app, KeyCode::Char('y'));
    assert!(matches!(app.dialog, Some(Dialog::Input { .. })));
    key(&mut app, KeyCode::Esc);
    assert!(
        matches!(app.dialog, Some(Dialog::Message { .. })),
        "deferred result shown after closing"
    );
    Ok(())
}

#[test]
fn custom_keybindings_apply_and_help_is_searchable()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("fab", None, "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "fab");
    let mut o = std::collections::BTreeMap::new();
    o.insert("browse.toggle".to_owned(), vec!["x".to_owned()]);
    app.bindings = keys::Bindings::from_overrides(&o);
    key(&mut app, KeyCode::Char('3'));
    settle(&mut app, &rx);
    app.browse.hits = vec![hit("AANobbMI", "Sodium")];
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(app.selection.count("fab"), 0, "rebound default disabled");
    key(&mut app, KeyCode::Char('x'));
    assert_eq!(app.selection.count("fab"), 1, "custom key works");
    key(&mut app, KeyCode::Char('?'));
    key(&mut app, KeyCode::Char('/'));
    text(&mut app, "toggle");
    let screen = render(&mut app, 140, 40)?;
    assert!(
        screen.contains("browse.toggle") && !screen.contains("instances.delete"),
        "{screen}"
    );
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('z'));
    assert!(!app.help);
    // An invalid file falls back to defaults with a warning, never a crash.
    std::fs::create_dir_all(&app.paths.config_dir)?;
    std::fs::write(
        app.paths.config_dir.join("tui-keys.toml"),
        "[keys]\n\"browse.toggle\" = \"esc\"\n",
    )?;
    let b = keys::Bindings::load(&app.paths.config_dir);
    assert!(!b.warnings.is_empty());
    std::fs::write(app.paths.config_dir.join("tui-keys.toml"), "not toml [[[")?;
    assert!(
        !keys::Bindings::load(&app.paths.config_dir)
            .warnings
            .is_empty()
    );
    Ok(())
}

#[test]
fn console_shows_historical_logs_with_filters_and_never_claims_live()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("a", None, "1.21.1")?)?;
    let logs = s.root().join("a/minecraft/logs");
    std::fs::create_dir_all(&logs)?;
    std::fs::write(
        logs.join("latest.log"),
        "[main/INFO]: hello\n[main/WARN]: careful accessToken=SECRET\n[main/ERROR]: boom\n",
    )?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "a");
    key(&mut app, KeyCode::Char('l'));
    let c = app.console.as_ref().ok_or("console")?;
    assert!(
        !c.live && !c.follow,
        "a log without a running launch is historical"
    );
    let screen = render(&mut app, 140, 30)?;
    assert!(
        screen.contains("Historical") && screen.contains("boom") && !screen.contains("SECRET"),
        "{screen}"
    );
    key(&mut app, KeyCode::Char('l'));
    key(&mut app, KeyCode::Char('l'));
    assert_eq!(
        app.console.as_ref().map(|c| c.visible().len()),
        Some(2),
        "warn and error"
    );
    key(&mut app, KeyCode::Char('/'));
    text(&mut app, "boom");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.console.as_ref().map(|c| c.visible().len()), Some(1));
    key(&mut app, KeyCode::Char('e'));
    assert!(
        std::fs::read_dir(s.root().join("a/log-exports"))?.count() == 1,
        "export written"
    );
    key(&mut app, KeyCode::Char('s'));
    assert!(app.dialog.is_none(), "no stop control for historical logs");
    key(&mut app, KeyCode::Esc);
    assert!(app.console.is_none());
    Ok(())
}

#[test]
fn worlds_and_servers_screen_lists_backs_up_and_edits()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use tui_mc_core::nbt;
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("a", None, "1.21.1")?)?;
    let w = s.root().join("a/minecraft/saves/W1");
    std::fs::create_dir_all(&w)?;
    let mut data = nbt::Compound::default();
    data.insert("LevelName", nbt::Tag::String("Le Monde 世界".into()));
    data.insert("GameType", nbt::Tag::Int(1));
    std::fs::write(
        w.join("level.dat"),
        nbt::write(&nbt::Root {
            name: String::new(),
            value: nbt::Compound(vec![("Data".into(), nbt::Tag::Compound(data))]),
            compression: nbt::Compression::Gzip,
        })?,
    )?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "a");
    key(&mut app, KeyCode::Char('w'));
    settle(&mut app, &rx);
    assert_eq!(app.tab, Tab::Worlds);
    let screen = render(&mut app, 140, 30)?;
    assert!(
        screen.contains("Le Monde 世界") && screen.contains("creative"),
        "{screen}"
    );
    key(&mut app, KeyCode::Char('b'));
    settle(&mut app, &rx);
    assert_eq!(tui_mc_core::worlds::backups(&s, "a", Some("W1"))?.len(), 1);
    key(&mut app, KeyCode::Char('x'));
    text(&mut app, "wrong");
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert!(w.is_dir(), "a mistyped name never deletes");
    key(&mut app, KeyCode::Char('v'));
    key(&mut app, KeyCode::Char('n'));
    text(&mut app, "Local @ 127.0.0.1:25565");
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert_eq!(tui_mc_core::servers::list(&s, "a")?.len(), 1);
    assert!(render(&mut app, 140, 30)?.contains("127.0.0.1:25565"));
    Ok(())
}

/// Live following, validated with a controlled stand-in: a launcher
/// process record marked running while the instance's process lock is held
/// (as the supervisor does), and lines appended over time. No game runs.
#[test]
fn console_follows_a_stand_in_live_session() -> std::result::Result<(), Box<dyn std::error::Error>>
{
    use std::io::Write;
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("a", None, "1.21.1")?)?;
    let root = s.root().join("a");
    std::fs::create_dir_all(root.join(".prism"))?;
    let log = root.join(".prism/console-standin.jsonl");
    let ev = |t: &str| {
        serde_json::to_string(&tui_mc_core::console::LogEvent {
            at_unix_ms: 1,
            stream: "stdout".into(),
            level: tui_mc_core::console::Level::Info,
            text: t.into(),
        })
    };
    std::fs::write(&log, format!("{}\n", ev("first")?))?;
    std::fs::write(
        root.join(".prism/process.json"),
        serde_json::to_vec(&serde_json::json!({
            "launch_id": "standin-1", "supervisor_pid": std::process::id(), "child_pid": std::process::id(),
            "started_at_unix_ms": 1, "finished_at_unix_ms": null, "state": "running", "exit_code": null,
            "signal": null, "playtime_ms": 0, "log_path": log, "crash_reports": []
        }))?,
    )?;
    let held = tui_mc_core::storage::FileLock::acquire(&root.join(".prism-process.lock"))?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "a");
    app.open_console("a");
    let c = app.console.as_ref().ok_or("console")?;
    assert!(c.live && c.follow, "the launcher's record says running");
    assert!(render(&mut app, 140, 30)?.contains("LIVE"));
    let mut f = std::fs::OpenOptions::new().append(true).open(&log)?;
    writeln!(f, "{}", ev("second")?)?;
    f.flush()?;
    assert!(app.tick().is_some(), "following schedules a bounded poll");
    assert_eq!(app.console.as_ref().map(|c| c.lines.len()), Some(2));
    key(&mut app, KeyCode::Char('f'));
    assert!(
        app.tick().is_none() || app.browse.due.is_some(),
        "paused: no polling"
    );
    key(&mut app, KeyCode::Char('s'));
    assert!(
        matches!(
            app.dialog,
            Some(Dialog::Confirm {
                pending: Pending::Stop(_),
                ..
            })
        ),
        "stop is offered for live sessions"
    );
    held.finish(Ok(()))?;
    Ok(())
}

#[test]
fn j_joins_on_worlds_and_servers_while_arrows_still_move()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use tui_mc_core::nbt;
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("a", None, "1.21.1")?)?;
    for (folder, name) in [("W1", "First"), ("W2", "Second")] {
        let w = s.root().join("a/minecraft/saves").join(folder);
        std::fs::create_dir_all(&w)?;
        let mut data = nbt::Compound::default();
        data.insert("LevelName", nbt::Tag::String(name.into()));
        std::fs::write(
            w.join("level.dat"),
            nbt::write(&nbt::Root {
                name: String::new(),
                value: nbt::Compound(vec![("Data".into(), nbt::Tag::Compound(data))]),
                compression: nbt::Compression::Gzip,
            })?,
        )?;
    }
    tui_mc_core::servers::add(&s, "a", "Home", "play.example.org:25565")?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "a");
    key(&mut app, KeyCode::Char('w'));
    settle(&mut app, &rx);
    let before = app.worlds_nav.selected;
    key(&mut app, KeyCode::Down);
    assert_ne!(app.worlds_nav.selected, before, "arrows navigate");
    let tasks = app.tasks.len();
    let sel = app.worlds_nav.selected;
    key(&mut app, KeyCode::Char('j'));
    assert_eq!(app.worlds_nav.selected, sel, "j does not move on Worlds");
    assert_eq!(app.tasks.len(), tasks + 1, "j starts a join task");
    settle(&mut app, &rx);
    let last = app.notes.back().map(|n| n.text.clone()).unwrap_or_default();
    assert!(
        last.contains("not prepared"),
        "honest preflight error, never a fake launch: {last}"
    );
    key(&mut app, KeyCode::Char('v'));
    key(&mut app, KeyCode::Char('j'));
    assert!(
        app.tasks
            .back()
            .is_some_and(|t| t.title.starts_with("Join Home")),
        "servers join too"
    );
    settle(&mut app, &rx);
    Ok(())
}

#[test]
fn every_screen_renders_in_every_density_and_selection_survives_changes()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    for i in 0..40 {
        s.create(&s.plan(
            &format!("i{i:02}"),
            Some(&format!("Instance 世界 {i}")),
            "1.21.1",
        )?)?;
    }
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "i00");
    for d in theme::Density::ALL {
        app.theme.density = d;
        for t in Tab::ALL {
            app.tab = t;
            for (w, h) in [(200, 60), (120, 32), (80, 24), (60, 18), (40, 10), (30, 8)] {
                render(&mut app, w, h)?; // never panics
            }
        }
    }
    // Home: the highlighted instance survives density changes.
    app.route = nav::Route::Home;
    let pos = app
        .home_rows()
        .iter()
        .position(|&i| app.instances[i].id == "i17")
        .ok_or("i17")?;
    app.home_nav.selected = pos;
    for d in theme::Density::ALL {
        app.theme.density = d;
        let screen = render(&mut app, 120, 32)?;
        assert_eq!(app.home_nav.selected, pos, "{d:?}: selection preserved");
        assert!(
            screen.contains("Instance 世界 17"),
            "{d:?}: the selection stays visible"
        );
        let detail = screen.contains("Minecraft 1.21.1 · Vanilla");
        assert_eq!(
            detail,
            d != theme::Density::Compact,
            "{d:?}: secondary line only above compact"
        );
    }
    // PageDown moves by the visible page in each density.
    let mut pages = Vec::new();
    for d in theme::Density::ALL {
        app.theme.density = d;
        app.home_nav = ListNav::default();
        render(&mut app, 120, 32)?;
        key(&mut app, KeyCode::PageDown);
        pages.push(app.home_nav.selected);
    }
    assert!(
        pages[0] > pages[1] && pages[1] > pages[2] && pages[2] > 0,
        "pages shrink with taller rows: {pages:?}"
    );
    // Small terminals fall back to one row per item.
    app.theme.density = theme::Density::Spacious;
    render(&mut app, 120, 10)?;
    assert_eq!(app.hit.row_height, 1);
    render(&mut app, 120, 40)?;
    assert_eq!(app.hit.row_height, 3);
    // The density setting persists.
    app.route = nav::Route::Settings;
    app.prefs.density = theme::Density::Compact;
    key(&mut app, KeyCode::Char('d'));
    assert_eq!(app.theme.density, theme::Density::Comfortable);
    assert_eq!(
        theme::load_prefs(&app.paths.config_dir).0.density,
        theme::Density::Comfortable
    );
    Ok(())
}

#[test]
fn tasks_pause_resume_and_cancel_while_paused()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    settle(&mut app, &rx);
    // A pausable task that waits for cancellation (stands in for a download).
    app.spawn(
        "Prepare/repair x",
        Some("x".into()),
        true,
        false,
        |_, _, c| async move {
            c.cancelled().await;
            Err(tui_mc_core::Error::Cancelled)
        },
    );
    let id = app.last_spawned.ok_or("spawned")?;
    if let Some(t) = app.tasks.iter_mut().find(|t| t.id == id) {
        t.resume = Some(Resume::Prepare("missing".into()));
    }
    // A non-pausable task.
    app.spawn("Scan", None, false, false, |_, _, c| async move {
        c.cancelled().await;
        Err(tui_mc_core::Error::Cancelled)
    });
    app.tab = Tab::Tasks;
    app.focus = Focus::Main;
    app.task_nav = ListNav::default(); // newest first: "Scan"
    key(&mut app, KeyCode::Char('p'));
    assert!(
        app.notes
            .back()
            .is_some_and(|n| n.text.contains("cannot be paused"))
    );
    key(&mut app, KeyCode::Char('c'));
    key(&mut app, KeyCode::Down); // the pausable one
    key(&mut app, KeyCode::Char('p'));
    assert!(
        app.tasks
            .iter()
            .any(|t| t.id == id && t.state == TaskState::Pausing)
    );
    settle(&mut app, &rx);
    assert!(
        app.tasks
            .iter()
            .any(|t| t.id == id && t.state == TaskState::Paused),
        "paused, not cancelled"
    );
    assert!(render(&mut app, 120, 30)?.contains("paused"));
    // Resume restarts the same work (here it fails fast: unknown instance).
    let before = app.next_task;
    key(&mut app, KeyCode::Char('r'));
    assert!(
        app.next_task > before && !app.tasks.iter().any(|t| t.id == id),
        "replaced by the resumed task"
    );
    assert!(
        app.tasks
            .back()
            .is_some_and(|t| t.title.ends_with("(resumed)") && t.resume.is_some())
    );
    settle(&mut app, &rx);
    // Cancel while paused.
    app.spawn(
        "Apply mod changes",
        None,
        true,
        false,
        |_, _, c| async move {
            c.cancelled().await;
            Err(tui_mc_core::Error::Cancelled)
        },
    );
    let id2 = app.last_spawned.ok_or("spawned")?;
    if let Some(t) = app.tasks.iter_mut().find(|t| t.id == id2) {
        t.resume = Some(Resume::Prepare("missing".into()));
    }
    app.task_nav = ListNav::default();
    key(&mut app, KeyCode::Char('p'));
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Char('c'));
    assert!(
        app.tasks
            .iter()
            .any(|t| t.id == id2 && t.state == TaskState::Cancelled && t.resume.is_none())
    );
    Ok(())
}

#[test]
fn resource_pack_order_editor_applies_atomically()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("rp", None, "1.20.1")?)?;
    let game = s.root().join("rp/minecraft");
    for n in ["Faithful 世界", "Dark UI"] {
        std::fs::create_dir_all(game.join("resourcepacks").join(n))?;
        std::fs::write(
            game.join("resourcepacks").join(n).join("pack.mcmeta"),
            br#"{"pack":{"pack_format":15,"description":"d"}}"#,
        )?;
    }
    std::fs::write(
        game.join("options.txt"),
        "fov:0.25\nresourcePacks:[\"vanilla\",\"file/Dark UI\",\"file/Faithful 世界\"]\nlang:en_us\n",
    )?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "rp");
    app.tab = Tab::Content;
    app.focus = Focus::Main;
    app.content_kind = ContentKind::ResourcePack;
    app.refresh_content();
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Char('o'));
    settle(&mut app, &rx);
    let names = app.pack_order.as_ref().ok_or("editor")?.names();
    assert_eq!(
        names,
        ["Faithful 世界", "Dark UI"],
        "highest priority first"
    );
    let screen = render(&mut app, 140, 30)?;
    assert!(
        screen.contains("highest priority first") && screen.contains("Faithful 世界"),
        "{screen}"
    );
    app.handle(Msg::Input(Event::Key(KeyEvent::new(
        KeyCode::Char('J'),
        KeyModifiers::SHIFT,
    ))));
    assert_eq!(
        app.pack_order.as_ref().ok_or("editor")?.names(),
        ["Dark UI", "Faithful 世界"]
    );
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt"))?
            .lines()
            .nth(1),
        Some("resourcePacks:[\"vanilla\",\"file/Dark UI\",\"file/Faithful 世界\"]"),
        "staged only"
    );
    key(&mut app, KeyCode::Char('a'));
    assert!(matches!(
        app.dialog,
        Some(Dialog::Confirm {
            pending: Pending::ApplyPackOrder { .. },
            ..
        })
    ));
    key(&mut app, KeyCode::Char('y'));
    settle(&mut app, &rx);
    let text = std::fs::read_to_string(game.join("options.txt"))?;
    assert!(
        text.contains("resourcePacks:[\"vanilla\",\"file/Faithful 世界\",\"file/Dark UI\"]"),
        "{text}"
    );
    assert!(
        text.starts_with("fov:0.25\n") && text.contains("lang:en_us"),
        "other options kept"
    );
    Ok(())
}

/// Opt-in performance measurement (`PRISM_TUI_BENCH=1`): render times per
/// density with large workloads; results are printed, not asserted.
#[test]
fn bench_large_workloads_per_density() -> std::result::Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("PRISM_TUI_BENCH").is_none() {
        return Ok(());
    }
    use tui_mc_core::nbt;
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    for i in 0..500 {
        s.create(&s.plan(
            &format!("i{i:03}"),
            Some(&format!("Instance {i}")),
            "1.21.1",
        )?)?;
    }
    let saves = s.root().join("i000/minecraft/saves");
    let mut data = nbt::Compound::default();
    data.insert("LevelName", nbt::Tag::String("World".into()));
    data.insert("LastPlayed", nbt::Tag::Long(1_764_460_000_000));
    let level = nbt::write(&nbt::Root {
        name: String::new(),
        value: nbt::Compound(vec![("Data".into(), nbt::Tag::Compound(data))]),
        compression: nbt::Compression::Gzip,
    })?;
    for w in 0..500 {
        let d = saves.join(format!("World {w:03}"));
        std::fs::create_dir_all(d.join("region"))?;
        std::fs::write(d.join("level.dat"), &level)?;
        std::fs::write(d.join("region/r.0.0.mca"), vec![0u8; 4096])?;
    }
    let t0 = Instant::now();
    let worlds = tui_mc_core::worlds::list(&s, "i000", &Cancellation::default())?;
    println!(
        "BENCH worlds::list 500 worlds: {:.1} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(worlds.len(), 500);
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "i000");
    for i in 0..selection::MAX_QUEUE {
        app.selection.add(
            "i000",
            selection::QueueItem {
                project_id: format!("P{i:03}"),
                slug: format!("p{i}"),
                title: format!("Project {i}"),
                kind: ContentKind::Mod,
                version: None,
                added: 0,
                stale: None,
            },
        )?;
    }
    let mut console =
        console::ConsoleView::open("i000", s.root().join("none.log"), "bench".into(), false);
    let _ = &mut console;
    let lines: String = (0..20_000)
        .map(|i| format!("[12:00:00] [main/INFO]: line {i} with some typical log text\n"))
        .collect();
    let log = s.root().join("i000/latest.log");
    std::fs::write(&log, lines)?;
    for d in theme::Density::ALL {
        app.theme.density = d;
        for (label, tab) in [
            ("overview", Tab::Overview),
            ("worlds(500)", Tab::Worlds),
            ("selection(64)", Tab::Queue),
        ] {
            app.enter_tab(tab);
            settle(&mut app, &rx);
            app.focus = Focus::Main;
            let mut times = Vec::new();
            for _ in 0..200 {
                let t = Instant::now();
                render(&mut app, 160, 48)?;
                times.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "BENCH {d:?} {label}: median {:.3} ms, p95 {:.3} ms (160x48, incl. buffer copy)",
                times[100], times[190]
            );
        }
        // dev.11 screens (500 instances on Home).
        for (label, route) in [
            ("home(500)", nav::Route::Home),
            ("settings", nav::Route::Settings),
            ("create", nav::Route::Create),
            ("about", nav::Route::About),
        ] {
            app.route = route;
            let mut times = Vec::new();
            for _ in 0..200 {
                let t = Instant::now();
                render(&mut app, 160, 48)?;
                times.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            times.sort_by(f64::total_cmp);
            println!(
                "BENCH {d:?} {label}: median {:.3} ms, p95 {:.3} ms (160x48, incl. buffer copy)",
                times[100], times[190]
            );
        }
        app.route = nav::Route::Workspace;
        app.console = Some(console::ConsoleView::open(
            "i000",
            log.clone(),
            "bench".into(),
            false,
        ));
        let mut times = Vec::new();
        for _ in 0..200 {
            let t = Instant::now();
            render(&mut app, 160, 48)?;
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "BENCH {d:?} console(20000 lines): median {:.3} ms, p95 {:.3} ms",
            times[100], times[190]
        );
        app.console = None;
    }
    Ok(())
}

/// Real restarts: each check builds a new App through `start` (the code
/// `tui-mc tui` runs), so persistence is tested end to end, not only the
/// serializer.
#[test]
fn preferences_survive_restarts_and_never_reset_each_other()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use theme::{Borders, Density, Overrides, ThemeName};
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let restart =
        |o: Overrides| -> std::result::Result<(App, Receiver<Msg>), Box<dyn std::error::Error>> {
            let (tx, rx) = sync_channel(QUEUE);
            let app = start(&paths, o, tx)?;
            Ok((app, rx))
        };
    let press = |app: &mut App, c: char| {
        app.route = nav::Route::Settings;
        app.focus = Focus::Main;
        key(app, KeyCode::Char(c));
    };
    // Defaults with no file.
    let (app, _rx) = restart(Overrides::default())?;
    assert_eq!(app.prefs, theme::Prefs::default());
    assert_eq!(app.theme.density, Density::Comfortable);
    drop(app);
    // Every theme × border × density combination survives a restart, and
    // changing one preference never resets the others.
    for name in ThemeName::ALL {
        for borders in Borders::ALL {
            for density in Density::ALL {
                let (mut app, _rx) = restart(Overrides::default())?;
                let mut guard = 0;
                while app.prefs.theme != name && guard < 8 {
                    let (b, d) = (app.prefs.borders, app.prefs.density);
                    press(&mut app, 't');
                    assert_eq!(
                        (app.prefs.borders, app.prefs.density),
                        (b, d),
                        "t keeps the others"
                    );
                    guard += 1;
                }
                while app.prefs.borders != borders && guard < 16 {
                    let (n, d) = (app.prefs.theme, app.prefs.density);
                    press(&mut app, 'a');
                    assert_eq!(
                        (app.prefs.theme, app.prefs.density),
                        (n, d),
                        "a keeps the others"
                    );
                    guard += 1;
                }
                while app.prefs.density != density && guard < 24 {
                    let (n, b) = (app.prefs.theme, app.prefs.borders);
                    press(&mut app, 'd');
                    assert_eq!(
                        (app.prefs.theme, app.prefs.borders),
                        (n, b),
                        "d keeps the others"
                    );
                    guard += 1;
                }
                let want = theme::Prefs {
                    theme: name,
                    borders,
                    density,
                    ..theme::Prefs::default()
                };
                assert_eq!(app.prefs, want);
                drop(app);
                let (app, _rx) = restart(Overrides::default())?;
                assert_eq!(app.prefs, want, "after restart");
                assert_eq!(app.theme.name, name);
                assert_eq!(app.theme.ascii, borders == Borders::Ascii);
                assert_eq!(app.theme.density, density);
            }
        }
    }
    // Environment overrides apply to the session only and are never saved:
    // with NO_COLOR and an ASCII terminal, changing the density keeps the
    // saved theme and borders.
    let (mut app, _rx) = restart(Overrides::default())?;
    while app.prefs
        != (theme::Prefs {
            theme: ThemeName::Light,
            borders: Borders::Unicode,
            density: Density::Compact,
            ..theme::Prefs::default()
        })
    {
        if app.prefs.theme != ThemeName::Light {
            press(&mut app, 't');
        } else if app.prefs.borders != Borders::Unicode {
            press(&mut app, 'a');
        } else {
            press(&mut app, 'd');
        }
    }
    drop(app);
    let forced = Overrides {
        mono: true,
        ascii: true,
    };
    let (mut app, _rx) = restart(forced)?;
    assert_eq!(app.theme.name, ThemeName::Mono);
    assert!(app.theme.ascii);
    press(&mut app, 'd');
    assert_eq!(app.theme.name, ThemeName::Mono, "still forced");
    drop(app);
    let (app, _rx) = restart(Overrides::default())?;
    assert_eq!(
        app.prefs,
        theme::Prefs {
            theme: ThemeName::Light,
            borders: Borders::Unicode,
            density: Density::Comfortable,
            ..theme::Prefs::default()
        },
        "overrides were not saved"
    );
    drop(app);
    // Unknown keys are kept, the file is replaced atomically, and the
    // three preferences are always written together.
    let file = paths.config_dir.join("tui.toml");
    let text = std::fs::read_to_string(&file)?;
    std::fs::write(&file, format!("{text}future_option = 7\n"))?;
    let (mut app, _rx) = restart(Overrides::default())?;
    press(&mut app, 'a');
    let text = std::fs::read_to_string(&file)?;
    assert!(text.contains("future_option = 7"), "{text}");
    assert!(
        text.contains("theme = \"light\"")
            && text.contains("borders = \"ascii\"")
            && text.contains("density = \"comfortable\""),
        "{text}"
    );
    drop(app);
    // Files written by dev.9 before this fix (no borders key) still load.
    std::fs::write(&file, "theme = \"high-contrast\"\ndensity = \"spacious\"\n")?;
    let (app, _rx) = restart(Overrides::default())?;
    assert_eq!(
        app.prefs,
        theme::Prefs {
            theme: ThemeName::HighContrast,
            borders: Borders::Unicode,
            density: Density::Spacious,
            ..theme::Prefs::default()
        }
    );
    drop(app);
    // Invalid values: defaults for those keys, the others kept, a warning.
    std::fs::write(
        &file,
        "theme = \"neon\"\nborders = \"ascii\"\ndensity = 3\n",
    )?;
    let (app, _rx) = restart(Overrides::default())?;
    assert_eq!(app.prefs.borders, Borders::Ascii);
    assert_eq!(app.prefs.theme, ThemeName::Dark);
    assert!(
        app.notes
            .iter()
            .any(|n| n.level == Level::Warn && n.text.contains("theme, density"))
    );
    drop(app);
    // A corrupt file never crashes; the next change keeps it aside.
    std::fs::write(&file, "theme = [unclosed\n")?;
    let (mut app, _rx) = restart(Overrides::default())?;
    assert_eq!(app.prefs, theme::Prefs::default());
    assert!(app.notes.iter().any(|n| n.text.contains("not valid TOML")));
    press(&mut app, 'd');
    let kept = std::fs::read_dir(&paths.config_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("tui.toml.invalid-")
        })
        .count();
    assert_eq!(
        kept, 1,
        "the invalid file is kept aside under a unique name"
    );
    assert_eq!(
        theme::load_prefs(&paths.config_dir).0.density,
        Density::Spacious
    );
    // A save that fails is reported, never silent; the change stays for
    // the session.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = &paths.config_dir;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o500))?;
        let writable = tempfile::NamedTempFile::new_in(dir).is_ok(); // root ignores modes
        press(&mut app, 'd');
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        if !writable {
            assert_eq!(app.prefs.density, Density::Compact);
            assert!(
                app.notes
                    .back()
                    .is_some_and(|n| n.level == Level::Error && n.text.contains("NOT saved")),
                "{:?}",
                app.notes.back().map(|n| &n.text)
            );
            assert_eq!(theme::load_prefs(dir).0.density, Density::Spacious);
        }
    }
    Ok(())
}

fn review_plan(approval: tui_mc_core::content::Approval) -> Plan {
    let item = |id: &str, vt: &str, approval| tui_mc_core::content::PlanItem {
        action: tui_mc_core::content::Action::Install,
        project_id: id.into(),
        slug: id.to_lowercase(),
        title: id.into(),
        version_id: format!("{id}-v"),
        version_number: "1.0".into(),
        version_type: vt.into(),
        date_published: String::new(),
        file: tui_mc_core::content::FileRef {
            filename: format!("{id}.jar"),
            url: String::new(),
            sha1: String::new(),
            sha512: String::new(),
            size: 10,
        },
        dependencies: vec![],
        dependency: id == "MEZZ",
        required_by: if id == "MEZZ" {
            vec!["JEI 31".into()]
        } else {
            vec![]
        },
        reason: "test".into(),
        channel_exception: vt != "release",
        pin: false,
        previous: None,
        approval,
    };
    Plan {
        kind: ContentKind::Mod,
        instance: "fab".into(),
        target: tui_mc_core::content::Target {
            minecraft: "1.21.1".into(),
            loader: None,
            loaders: vec!["fabric".into()],
        },
        channel: ChannelPolicy::PreferRelease,
        items: vec![
            item("JEI", "release", tui_mc_core::content::Approval::NotNeeded),
            item("MEZZ", "beta", approval),
        ],
        optional: vec![],
        notes: vec![],
        up_to_date: vec![],
        skipped_pinned: vec![],
        already_installed: vec![],
        download_files: 2,
        download_bytes: 20,
        approved: None,
        cache_hits: 0,
    }
}

#[test]
fn the_review_needs_approval_reports_conflicts_and_one_action_approves_all()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use tui_mc_core::content::{Approval, ConflictKind, ConflictReport, Diagnostic};
    let (_t, mut app, rx) = app()?;
    settle(&mut app, &rx);
    let outcome = |conflicts: Vec<ConflictReport>| work::BatchOutcome {
        instance: "fab".into(),
        ids: vec!["JEI".into()],
        plans: vec![review_plan(Approval::Required)],
        conflicts,
        policy: ChannelPolicy::PreferRelease,
    };
    // A blocking problem: y and A refuse; the problem and its fix show.
    let report = ConflictReport {
        instance: "fab".into(),
        kind: ContentKind::Mod,
        policy: ChannelPolicy::Release,
        minecraft: "26.3".into(),
        loaders: vec!["fabric".into()],
        diagnostics: vec![
            Diagnostic::new(
                ConflictKind::ChannelRestricted,
                "Nvidium (nvidium)",
                "Nvidium has only beta builds",
            )
            .id("NVIDIUM0"),
        ],
        complete: true,
        unexplored: Vec::new(),
    };
    app.batch_busy = Some("fab".into());
    app.open_review(outcome(vec![report]));
    let screen = render(&mut app, 160, 40)?;
    assert!(
        screen.contains("1 blocking problem")
            && screen.contains("Release-channel restriction: Nvidium"),
        "{screen}"
    );
    key(&mut app, KeyCode::Char('y'));
    assert!(
        matches!(app.dialog, Some(Dialog::Review(_))),
        "not installed with a blocking problem"
    );
    key(&mut app, KeyCode::Char('A'));
    assert!(matches!(app.dialog, Some(Dialog::Review(_))));
    // e on the restriction: a one-time exception, never persisted.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char('e'));
    let how = app.batch_how.get("fab").ok_or("exception recorded")?;
    assert_eq!(how.allow.len(), 1);
    assert_eq!(how.allow[0].project, "NVIDIUM0");
    settle(&mut app, &rx);
    app.dialog = None;
    // p changes this batch's policy only.
    app.batch_busy = Some("fab".into());
    app.open_review(outcome(vec![]));
    key(&mut app, KeyCode::Char('p'));
    assert_eq!(
        app.batch_how.get("fab").and_then(|h| h.policy),
        Some(ChannelPolicy::Release)
    );
    settle(&mut app, &rx);
    app.dialog = None;
    // No conflicts: the pre-release must be approved; Space approves it.
    app.batch_busy = Some("fab".into());
    app.open_review(outcome(vec![]));
    let screen = render(&mut app, 160, 40)?;
    assert!(
        screen.contains("needs approval") && screen.contains("MEZZ"),
        "{screen}"
    );
    key(&mut app, KeyCode::Char('y'));
    assert!(
        matches!(app.dialog, Some(Dialog::Review(_))),
        "y alone does not approve"
    );
    // Move to the MEZZ row and approve it.
    for _ in 0..3 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Char(' '));
    if let Some(Dialog::Review(r)) = &app.dialog {
        assert_eq!(
            r.unapproved(),
            0,
            "Space approved the highlighted pre-release"
        );
    } else {
        return Err("review".into());
    }
    app.dialog = None;
    // A: one explicit action approves every shown exception and installs.
    app.batch_busy = Some("fab".into());
    app.open_review(outcome(vec![]));
    key(&mut app, KeyCode::Char('A'));
    assert!(app.dialog.is_none(), "review closed");
    let t = app.tasks.back().ok_or("task")?;
    assert!(t.title.starts_with("Install batch"), "{}", t.title);
    match &t.resume {
        Some(Resume::Batch { plans, .. }) => {
            assert!(
                plans[0].unapproved().is_empty(),
                "approval bound to this plan"
            );
            assert!(plans[0].check_approved().is_ok());
        }
        _ => return Err("batch resume".into()),
    }
    settle(&mut app, &rx);
    Ok(())
}

#[test]
fn selections_survive_restarts_merge_across_processes_and_corrupt_files_are_kept()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let item = |p: &str| selection::QueueItem {
        project_id: p.into(),
        slug: p.to_lowercase(),
        title: p.into(),
        kind: ContentKind::Mod,
        version: None,
        added: 0,
        stale: None,
    };
    let start_app = || -> std::result::Result<(App, Receiver<Msg>), Box<dyn std::error::Error>> {
        let (tx, rx) = sync_channel(QUEUE);
        Ok((start(&paths, theme::Overrides::default(), tx)?, rx))
    };
    let (mut a, _ra) = start_app()?;
    a.selection.add("i1", item("SODIUM"))?;
    a.selection.add("i1", item("IRIS"))?;
    a.selection
        .set_version("i1", "IRIS", Some(("v1".into(), "1.7".into())));
    a.handle(Msg::Progress);
    assert!(!a.selection.dirty(), "saved after the event");
    // Another launcher process edits another instance meanwhile.
    let (mut b, _rb) = start_app()?;
    b.selection.add("i2", item("LITHIUM"))?;
    b.handle(Msg::Progress);
    a.selection.add("i1", item("FERRITE"))?;
    a.handle(Msg::Progress);
    drop(a);
    drop(b);
    let (c, _rc) = start_app()?;
    assert_eq!(c.selection.count("i1"), 3, "restored");
    assert_eq!(
        c.selection.count("i2"),
        1,
        "the other process's queue was merged, not lost"
    );
    assert_eq!(
        c.selection.items("i1")[1].version,
        Some(("v1".into(), "1.7".into())),
        "exact versions are kept"
    );
    assert!(c.selection.items("i1").iter().all(|i| i.added > 0));
    drop(c);
    // Persistence off: nothing loaded or saved.
    let file = paths.config_dir.join("tui.toml");
    std::fs::create_dir_all(&paths.config_dir)?;
    std::fs::write(&file, "selections = false\n")?;
    let (mut d, _rd) = start_app()?;
    assert_eq!(d.selection.count("i1"), 0);
    d.selection.add("i3", item("X"))?;
    d.handle(Msg::Progress);
    drop(d);
    std::fs::write(&file, "selections = true\n")?;
    let (e, _re) = start_app()?;
    assert_eq!((e.selection.count("i1"), e.selection.count("i3")), (3, 0));
    drop(e);
    // A corrupt file is kept aside, never destroyed; the TUI starts empty.
    let saved = super::persist::state_path(&paths.data_dir, selection::FILE);
    std::fs::write(&saved, b"{not json")?;
    let (f, _rf) = start_app()?;
    assert_eq!(f.selection.count("i1"), 0);
    assert!(f.notes.iter().any(|n| n.text.contains("kept as")));
    let kept = std::fs::read_dir(saved.parent().ok_or("dir")?)?
        .filter_map(|e| e.ok())
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("selections.json.invalid-")
        });
    assert!(kept);
    Ok(())
}

#[test]
fn finished_tasks_are_recorded_in_the_persistent_history()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let (tx, rx) = sync_channel(QUEUE);
    let mut app = start(&paths, theme::Overrides::default(), tx)?;
    settle(&mut app, &rx);
    app.spawn(
        "Prepare nothing",
        Some("x".into()),
        false,
        false,
        |_, _, _| async {
            Err(Error::Network {
                operation: "versions",
                kind: "timeout",
            })
        },
    );
    settle(&mut app, &rx);
    let r = app
        .history
        .records
        .iter()
        .find(|r| r.title == "Prepare nothing")
        .ok_or("recorded")?;
    assert_eq!(r.status, super::history::Status::Failed);
    assert!(r.message.contains("timeout"));
    // The history view (Home → T → H) lists and filters it.
    app.open_global_tasks();
    key(&mut app, KeyCode::Char('H'));
    assert!(render(&mut app, 140, 30)?.contains("Prepare nothing"));
    key(&mut app, KeyCode::Char('f'));
    assert_eq!(app.history_rows().len(), 1, "failed filter");
    key(&mut app, KeyCode::Char('f'));
    assert!(app.history_rows().is_empty(), "interrupted filter");
    Ok(())
}

#[test]
fn datapack_screen_lists_enables_imports_and_removes_per_world()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use tui_mc_core::nbt;
    let (t, mut app, rx) = app()?;
    let s = work::store(&app.paths)?;
    s.create(&s.plan("a", None, "1.21.1")?)?;
    let w = s.root().join("a/minecraft/saves/W1");
    std::fs::create_dir_all(w.join("datapacks/terra"))?;
    std::fs::write(
        w.join("datapacks/terra/pack.mcmeta"),
        br#"{"pack":{"pack_format":48,"description":"Terrain"}}"#,
    )?;
    let mut data = nbt::Compound::default();
    data.insert("LevelName", nbt::Tag::String("W1".into()));
    data.insert("Unknown", nbt::Tag::Long(42));
    data.insert(
        "DataPacks",
        nbt::Tag::Compound(nbt::Compound(vec![
            (
                "Enabled".into(),
                nbt::Tag::List(8, vec![nbt::Tag::String("vanilla".into())]),
            ),
            ("Disabled".into(), nbt::Tag::List(0, vec![])),
        ])),
    );
    let level = |d: nbt::Compound| {
        nbt::write(&nbt::Root {
            name: String::new(),
            value: nbt::Compound(vec![("Data".into(), nbt::Tag::Compound(d))]),
            compression: nbt::Compression::Gzip,
        })
    };
    std::fs::write(w.join("level.dat"), level(data)?)?;
    open(&mut app, "a");
    app.open_datapacks("a".into(), "W1".into());
    settle(&mut app, &rx);
    let screen = render(&mut app, 150, 36)?;
    assert!(
        screen.contains("Datapacks · W1") && screen.contains("terra") && screen.contains("new"),
        "{screen}"
    );
    // Space enables it in level.dat (backed up first, unknown NBT kept).
    key(&mut app, KeyCode::Char(' '));
    settle(&mut app, &rx);
    let root = nbt::read(&std::fs::read(w.join("level.dat"))?)?;
    let enabled = format!("{:?}", root.value);
    assert!(
        enabled.contains("file/terra") && enabled.contains("Unknown"),
        "{enabled}"
    );
    assert_eq!(
        app.datapacks.as_ref().ok_or("screen")?.packs[0].state,
        tui_mc_core::datapacks::State::Enabled
    );
    // Import a folder pack (validated), then remove it (recoverable).
    let src = t.path().join("extra");
    std::fs::create_dir_all(&src)?;
    std::fs::write(
        src.join("pack.mcmeta"),
        br#"{"pack":{"pack_format":48,"description":"Extra"}}"#,
    )?;
    key(&mut app, KeyCode::Char('i'));
    for c in src.to_string_lossy().chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    settle(&mut app, &rx);
    assert_eq!(app.datapacks.as_ref().ok_or("screen")?.packs.len(), 2);
    key(&mut app, KeyCode::Char('x'));
    key(&mut app, KeyCode::Char('y'));
    settle(&mut app, &rx);
    assert_eq!(app.datapacks.as_ref().ok_or("screen")?.packs.len(), 1);
    assert!(
        app.notes
            .iter()
            .any(|n| n.text.contains("removed; kept at")),
        "removal is recoverable"
    );
    // A world open in Minecraft (session.lock held) is read-only here.
    #[cfg(unix)]
    {
        let lock = w.join("session.lock");
        std::fs::write(&lock, b"x")?;
        let mut child = std::process::Command::new("python3")
            .args(["-I", "-c", "import fcntl,sys,time\nf=open(sys.argv[1],'r+')\nfcntl.lockf(f,fcntl.LOCK_EX|fcntl.LOCK_NB)\nprint('locked',flush=True)\ntime.sleep(30)", lock.to_str().ok_or("path")?])
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().ok_or("stdout")?),
            &mut line,
        )?;
        key(&mut app, KeyCode::Char('r'));
        settle(&mut app, &rx);
        key(&mut app, KeyCode::Char(' '));
        let refused = app
            .notes
            .back()
            .is_some_and(|n| n.text.contains("open in Minecraft"));
        let _ = child.kill();
        let _ = child.wait();
        assert!(refused);
        assert!(render(&mut app, 150, 36)?.contains("read-only"));
    }
    key(&mut app, KeyCode::Esc);
    assert!(app.datapacks.is_none());
    Ok(())
}

/// dev.9 review #1: `c` while a batch is pausing ends it as cancelled (it
/// cannot be resumed any more) and releases the batch.
#[test]
fn cancelling_a_pausing_batch_ends_it_and_releases_the_batch()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    settle(&mut app, &rx);
    app.batch_busy = Some("fab".into());
    app.spawn(
        "Install batch of 2 into fab",
        Some("fab".into()),
        true,
        false,
        |_, _, c| async move {
            c.cancelled().await;
            Err(tui_mc_core::Error::Cancelled)
        },
    );
    let id = app.last_spawned.ok_or("spawned")?;
    app.batch_task = Some(id);
    if let Some(t) = app.tasks.iter_mut().find(|t| t.id == id) {
        t.resume = Some(Resume::Batch {
            instance: "fab".into(),
            plans: vec![],
            ids: vec![],
        });
    }
    app.tab = Tab::Tasks;
    app.focus = Focus::Main;
    app.task_nav = ListNav::default();
    key(&mut app, KeyCode::Char('p'));
    assert!(
        app.tasks
            .iter()
            .any(|t| t.id == id && t.state == TaskState::Pausing)
    );
    key(&mut app, KeyCode::Char('c'));
    settle(&mut app, &rx);
    let t = app.tasks.iter().find(|t| t.id == id).ok_or("task")?;
    assert_eq!(
        t.state,
        TaskState::Cancelled,
        "not a resumable-looking pause"
    );
    assert!(
        app.batch_busy.is_none() && app.batch_task.is_none(),
        "batch released"
    );
    Ok(())
}

// ---- dev.11: Home, navigation, creation, settings, language ----

/// `tui-mc tui` opens on Home: the title, real instances (never examples),
/// and "+ Create instance" as the last entry, also with no instances.
#[test]
fn home_is_the_first_screen_and_create_is_always_the_last_entry()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let (tx, rx) = sync_channel(QUEUE);
    let mut app = start(&paths, theme::Overrides::default(), tx)?;
    settle(&mut app, &rx);
    assert_eq!(app.route, nav::Route::Home, "Home is the startup screen");
    let screen = render(&mut app, 120, 36)?;
    // One horizontal outlined title (TUI and LAUNCHER on the same rows),
    // the letter-spaced subtitle, and the rounded instance card.
    let first = screen
        .lines()
        .find(|l| l.contains("████████╗"))
        .ok_or("title")?;
    assert!(
        first.contains("████████╗██╗   ██╗██╗") && first.contains("██████╗ "),
        "{screen}"
    );
    assert!(screen.contains("A   l i g h t w e i g h t   M i n e c r a f t"));
    assert!(
        screen.contains("╭ Your instances ") && screen.contains("╰"),
        "{screen}"
    );
    assert_eq!(home::title_width(), 90);
    assert!(screen.contains("+ Create instance") && screen.contains("first one"));
    assert!(
        !screen.contains("Mods & content") && !screen.contains("Menu"),
        "no sidebar on Home"
    );
    // Enter on the only entry (Create) opens the creation screen.
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.route, nav::Route::Create);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    // Real instances, then Create last; the ASCII title on ASCII borders.
    let s = store(&app)?;
    s.create(&s.plan("smp", Some("SMP"), "26.3")?)?;
    s.create(&s.plan("survival", Some("Vanilla Survival"), "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    let screen = render(&mut app, 120, 36)?;
    let smp = screen.find("SMP").ok_or("SMP")?;
    let surv = screen.find("Vanilla Survival").ok_or("survival")?;
    let create = screen.find("+ Create instance").ok_or("create")?;
    assert!(smp < create && surv < create, "Create is last: {screen}");
    assert!(screen.contains("Minecraft 26.3 · Vanilla"));
    let card = screen.find("╭ Your instances").ok_or("card")?;
    let divider = screen[smp..].find("────").ok_or("divider")? + smp;
    assert!(card < smp && surv < divider && divider < create, "{screen}");
    // 80 columns: the plain block face, still one line; small terminals
    // drop the card's padding before paging.
    let mid = render(&mut app, 80, 24)?;
    assert!(mid.contains("█████ █   █ ███"), "{mid}");
    let small = render(&mut app, 60, 20)?;
    assert!(
        small.contains("+ Create instance") && !small.contains(" / 4 "),
        "{small}"
    );
    assert!(
        mid.contains("+ Create instance") && mid.contains("╭"),
        "{mid}"
    );
    app.theme.ascii = true;
    let ascii = render(&mut app, 120, 36)?;
    assert!(ascii.contains("##### #   # ###"), "{ascii}");
    assert!(
        ascii.contains("+ Your instances · by name -") && !ascii.contains("╭"),
        "{ascii}"
    );
    assert!(!ascii.contains('█'), "{ascii}");
    app.theme.ascii = false;
    // Narrow or short terminals: one-line title, still usable.
    let small = render(&mut app, 50, 14)?;
    assert!(
        small.contains("T U I   L A U N C H E R") && small.contains("SMP"),
        "{small}"
    );
    // Keys: s settings, a about, Esc back; / filters (typed text is never
    // a shortcut); Enter opens the workspace, never launches.
    key(&mut app, KeyCode::Char('s'));
    assert_eq!(app.route, nav::Route::Settings);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    key(&mut app, KeyCode::Char('a'));
    assert_eq!(app.route, nav::Route::About);
    assert!(render(&mut app, 120, 40)?.contains("Not affiliated with Mojang or Microsoft"));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    key(&mut app, KeyCode::Char('/'));
    text(&mut app, "surv q");
    assert!(!app.quit, "q was typed into the filter");
    assert_eq!(app.home_rows().len(), 0);
    key(&mut app, KeyCode::Backspace);
    key(&mut app, KeyCode::Backspace);
    assert_eq!(app.home_rows().len(), 1);
    key(&mut app, KeyCode::Enter); // stop typing
    key(&mut app, KeyCode::Enter); // open
    assert_eq!(app.route, nav::Route::Workspace);
    assert_eq!(app.current.as_deref(), Some("survival"));
    assert_eq!(app.tab, Tab::Overview, "the workspace starts on Overview");
    assert!(
        app.tasks.iter().all(|t| !t.title.starts_with("Launch")),
        "never launched"
    );
    let ws = render(&mut app, 140, 36)?;
    assert!(
        ws.contains("1 Overview") && ws.contains("7 Servers") && ws.contains(", Instance settings"),
        "{ws}"
    );
    assert!(
        !ws.contains("Accounts") && !ws.contains("Import Prism") && !ws.contains("Diagnostics"),
        "{ws}"
    );
    // Esc returns Home with the opened instance highlighted.
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    let rows = app.home_rows();
    assert_eq!(app.instances[rows[app.home_nav.selected]].id, "survival");
    // Large lists scroll and keep the selection visible.
    for i in 0..300 {
        s.create(&s.plan(
            &format!("x{i:03}"),
            Some(&format!("Instance {i}")),
            "1.20.1",
        )?)?;
    }
    app.refresh_instances();
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Esc); // clears the remaining filter
    assert!(app.home_query.text().is_empty());
    key(&mut app, KeyCode::End);
    let screen = render(&mut app, 100, 30)?;
    assert!(
        screen.contains("+ Create instance") && screen.contains("/ 303"),
        "{screen}"
    );
    Ok(())
}

/// Escape: dialogs, then text fields, then nested views, then Home; tasks
/// keep running and stay with their instance across switches.
#[test]
fn escape_layers_and_tasks_survive_switching_instances()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("a", None, "1.21.1")?)?;
    s.create(&s.plan("b", None, "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    open(&mut app, "a");
    app.spawn(
        "Prepare/repair a",
        Some("a".into()),
        true,
        false,
        |_, _, c| async move {
            c.cancelled().await;
            Err(Error::Cancelled)
        },
    );
    let task = app.last_spawned.ok_or("spawned")?;
    // A dialog closes first.
    key(&mut app, KeyCode::Char('R'));
    assert!(app.dialog.is_some());
    key(&mut app, KeyCode::Esc);
    assert!(app.dialog.is_none());
    assert_eq!(app.route, nav::Route::Workspace);
    // A text field stops capturing first.
    key(&mut app, KeyCode::Char('3'));
    key(&mut app, KeyCode::Char('/'));
    text(&mut app, "sod");
    key(&mut app, KeyCode::Esc);
    assert!(!app.browse.typing);
    assert_eq!(app.route, nav::Route::Workspace);
    // Then the workspace returns Home; the task keeps running.
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    assert!(render(&mut app, 120, 36)?.contains("1 task running"));
    // Another instance: its Tasks screen shows only its own tasks (and
    // instance-less ones); `a` shows every task.
    let rows = app.home_rows();
    app.home_nav.selected = rows
        .iter()
        .position(|&i| app.instances[i].id == "b")
        .ok_or("b")?;
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.current.as_deref(), Some("b"));
    key(&mut app, KeyCode::Char('9'));
    assert!(
        app.visible_tasks()
            .iter()
            .all(|&i| app.tasks[i].instance.as_deref() != Some("a"))
    );
    key(&mut app, KeyCode::Char('a'));
    let pos = app
        .visible_tasks()
        .iter()
        .position(|&i| app.tasks[i].id == task)
        .ok_or("visible")?;
    // Cancelling from b's workspace cancels a's task (by its id).
    app.task_nav.selected = pos;
    key(&mut app, KeyCode::Char('c'));
    settle(&mut app, &rx);
    let t = app.tasks.iter().find(|t| t.id == task).ok_or("task")?;
    assert_eq!(t.state, TaskState::Cancelled);
    assert_eq!(t.instance.as_deref(), Some("a"), "ownership unchanged");
    // Stale results for a never reach b's views.
    app.apply_output(
        Output::Worlds(Box::new(WorldsView {
            instance: "a".into(),
            worlds: Vec::new(),
            servers: Vec::new(),
            backups: 0,
        })),
        true,
        "",
    );
    assert!(app.worlds.as_ref().is_none_or(|w| w.instance == "b"));
    let ov = workspace::overview(&app.paths, "a")?;
    app.apply_output(Output::Overview(Box::new(ov)), true, "");
    assert!(app.overview.as_ref().is_none_or(|o| o.instance == "b"));
    // Home → T lists every task; Esc returns Home.
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(app.route, nav::Route::Tasks);
    assert!(render(&mut app, 120, 30)?.contains("Prepare/repair a"));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    Ok(())
}

/// The creation form validates everything locally and creates nothing
/// until the confirmation; stale loader lists are dropped.
#[test]
fn creation_validates_and_creates_only_after_confirmation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("taken", None, "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    key(&mut app, KeyCode::Char('n'));
    assert_eq!(app.route, nav::Route::Create);
    // The manifest arrives (stand-in for the background request).
    app.create.versions = create::Load::Ready(vec![
        ("26.3".into(), "release".into()),
        ("26.3-rc1".into(), "snapshot".into()),
        ("1.21.1".into(), "release".into()),
        ("b1.7.3".into(), "old_beta".into()),
    ]);
    // Name → identifier follows it.
    text(&mut app, "Été Survie");
    assert_eq!(app.create.id.text(), "t-survie");
    key(&mut app, KeyCode::Tab); // identifier
    for _ in 0..20 {
        key(&mut app, KeyCode::Backspace);
    }
    text(&mut app, "taken");
    assert!(
        app.validate_custom()
            .is_err_and(|e| e.contains("already exists")),
        "duplicate identifiers are refused"
    );
    for _ in 0..5 {
        key(&mut app, KeyCode::Backspace);
    }
    text(&mut app, "Bad Id!");
    assert!(app.validate_custom().is_err());
    for _ in 0..7 {
        key(&mut app, KeyCode::Backspace);
    }
    text(&mut app, "ete");
    // Version type and search, from the official manifest only.
    key(&mut app, KeyCode::Tab); // category
    key(&mut app, KeyCode::Right);
    assert_eq!(app.create.shown_versions().len(), 1, "snapshots");
    key(&mut app, KeyCode::Left);
    key(&mut app, KeyCode::Tab); // version
    text(&mut app, "1.21");
    assert_eq!(app.create.version().as_deref(), Some("1.21.1"));
    // A loader: a stale list (older sequence) is ignored.
    key(&mut app, KeyCode::Tab); // loader
    key(&mut app, KeyCode::Right); // Fabric
    assert!(matches!(app.create.lversions, create::Load::Loading));
    let seq = app.create.seq;
    app.apply_output(
        Output::CreateLoaders(seq.wrapping_sub(1), Ok(Vec::new())),
        true,
        "",
    );
    assert!(
        matches!(app.create.lversions, create::Load::Loading),
        "stale dropped"
    );
    assert!(app.validate_custom().is_err_and(|e| e.contains("loading")));
    app.apply_output(
        Output::CreateLoaders(
            seq,
            Ok(vec![crate::milestone4::VersionRow {
                version: "0.17.2".into(),
                stable: true,
                channel: "stable",
                recommended: false,
            }]),
        ),
        true,
        "",
    );
    // Game-file restriction: a loader needs Minecraft's game files: refused before anything
    // is created, with the localized explanation.
    assert!(
        app.validate_custom()
            .is_err_and(|e| e.contains("pre-alpha") && e.contains("Prepare now"))
    );
    assert!(
        !app.create.prepare,
        "preparation is off by default while restricted"
    );
    app.create.loader = 0; // Vanilla, metadata only
    let req = app.validate_custom()?;
    assert_eq!((req.id.as_str(), req.version.as_str()), ("ete", "1.21.1"));
    assert_eq!(req.loader, None);
    assert!(!req.prepare);
    app.create.prepare = true;
    assert!(app.validate_custom().is_err(), "preparing is refused too");
    app.create.prepare = false;
    // Create asks first; declining creates nothing and keeps the form.
    key(
        &mut app,
        KeyCode::Char('r'), /* ignored on the loader field */
    );
    app.create.field = 7;
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        app.dialog,
        Some(Dialog::Confirm {
            pending: Pending::CreateInstance(_),
            ..
        })
    ));
    let screen = render(&mut app, 140, 40)?;
    assert!(
        screen.contains("Create instance?") && screen.contains("Java is chosen"),
        "{screen}"
    );
    key(&mut app, KeyCode::Char('n'));
    settle(&mut app, &rx);
    assert!(
        s.get("ete").is_err(),
        "nothing created without confirmation"
    );
    assert_eq!(
        app.create.name.text(),
        "Été Survie",
        "the form keeps its values"
    );
    // CurseForge is visibly unavailable; Prism import lives here now.
    app.create.in_methods = true;
    for _ in 0..4 {
        key(&mut app, KeyCode::Down);
    }
    assert!(render(&mut app, 140, 30)?.contains("CurseForge is not available"));
    key(&mut app, KeyCode::Up);
    assert_eq!(app.create.method, 3);
    assert!(render(&mut app, 140, 30)?.contains("Prism"));
    Ok(())
}

/// Language: switching applies immediately, persists atomically with the
/// other preferences, survives a restart, and an unknown value falls back.
#[test]
fn language_switches_immediately_and_survives_restarts()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let boot = || -> std::result::Result<(App, Receiver<Msg>), Box<dyn std::error::Error>> {
        let (tx, rx) = sync_channel(QUEUE);
        Ok((start(&paths, theme::Overrides::default(), tx)?, rx))
    };
    let (mut app, rx) = boot()?;
    settle(&mut app, &rx);
    i18n::set(0);
    key(&mut app, KeyCode::Char('d')); // nothing on Home: density stays
    app.open_settings(settings_ui::CAT_LANGUAGE);
    key(&mut app, KeyCode::Enter); // into the rows
    key(&mut app, KeyCode::Down); // Français
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.prefs.language, Some("fr"));
    assert!(
        render(&mut app, 120, 30)?.contains("Paramètres"),
        "applied without restart"
    );
    key(&mut app, KeyCode::Char('t')); // theme changes too; language kept
    let theme_now = app.prefs.theme;
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    let home = render(&mut app, 120, 36)?;
    assert!(
        home.contains("Vos instances") && home.contains("Créer une instance"),
        "{home}"
    );
    drop(app);
    i18n::set(0);
    let (mut app, rx) = boot()?;
    settle(&mut app, &rx);
    assert_eq!(app.prefs.language, Some("fr"));
    assert_eq!(app.prefs.theme, theme_now);
    assert!(
        render(&mut app, 120, 36)?.contains("Vos instances"),
        "after restart"
    );
    // Long French labels on a narrow terminal never break the layout.
    for (w, h) in [(40, 10), (60, 16), (80, 24)] {
        app.route = nav::Route::Settings;
        render(&mut app, w, h)?;
        app.route = nav::Route::Create;
        render(&mut app, w, h)?;
        app.route = nav::Route::Home;
        render(&mut app, w, h)?;
    }
    drop(app);
    // An unknown language falls back with a warning, never a crash.
    let file = paths.config_dir.join("tui.toml");
    let text = std::fs::read_to_string(&file)?.replace("language = \"fr\"", "language = \"xx\"");
    std::fs::write(&file, text)?;
    let (prefs, warning) = theme::load_prefs(&paths.config_dir);
    assert_eq!(prefs.language, None);
    assert!(warning.is_some_and(|w| w.contains("language")));
    i18n::set(0);
    Ok(())
}

/// Two launcher processes changing different preferences keep both.
#[test]
fn concurrent_processes_keep_each_others_preferences()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let (tx1, _r1) = sync_channel(QUEUE);
    let (tx2, _r2) = sync_channel(QUEUE);
    let mut a = start(&paths, theme::Overrides::default(), tx1)?;
    let mut b = start(&paths, theme::Overrides::default(), tx2)?;
    a.route = nav::Route::Settings;
    b.route = nav::Route::Settings;
    key(&mut a, KeyCode::Char('t')); // A: theme
    key(&mut b, KeyCode::Char('d')); // B: density (stale copy of theme)
    let (saved, _) = theme::load_prefs(&paths.config_dir);
    assert_eq!(saved.theme, a.prefs.theme, "A's theme survives B's save");
    assert_eq!(saved.density, b.prefs.density);
    assert_eq!(b.prefs.theme, a.prefs.theme, "B adopts A's saved change");
    // Unknown keys survive both.
    let file = paths.config_dir.join("tui.toml");
    let mut text = std::fs::read_to_string(&file)?;
    text.push_str("future_key = 7\n");
    std::fs::write(&file, text)?;
    key(&mut a, KeyCode::Char('a'));
    assert!(std::fs::read_to_string(&file)?.contains("future_key = 7"));
    Ok(())
}

/// Controls: a rebinding is validated as a whole; conflicts and reserved
/// keys are refused and leave the file unchanged.
#[test]
fn controls_rebinding_is_validated_before_saving()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let dir = t.path();
    assert!(
        keys::save_override(dir, "tasks.cancel", "p").is_err(),
        "conflicts with tasks.pause"
    );
    assert!(!dir.join("tui-keys.toml").exists());
    assert!(
        keys::save_override(dir, "home.about", "esc").is_err(),
        "reserved"
    );
    assert!(
        keys::save_override(dir, "home.about", "i").is_err(),
        "conflicts with home.icon"
    );
    let b = keys::save_override(dir, "home.about", "y")?;
    let k = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
    assert_eq!(
        b.translate("home", k).map(|k| k.code),
        Some(KeyCode::Char('a'))
    );
    let reloaded = keys::Bindings::load(dir);
    assert!(reloaded.warnings.is_empty());
    assert_eq!(
        reloaded.translate("home", k).map(|k| k.code),
        Some(KeyCode::Char('a'))
    );
    // Through the Settings screen: Enter on an action waits for the key.
    let (_t2, mut app, _rx) = app()?;
    app.open_settings(settings_ui::CAT_CONTROLS);
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('/'));
    text(&mut app, "home.new");
    key(&mut app, KeyCode::Enter);
    let pos = app
        .settings_rows()
        .iter()
        .position(|r| r.act == Some(settings_ui::Act::EditKey("home.new")))
        .ok_or("row")?;
    app.settings.nav.selected = pos;
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.settings.capture, Some("home.new"));
    key(&mut app, KeyCode::Char('c'));
    assert!(app.bindings.effective["home.new"].contains(&"c".to_owned()));
    Ok(())
}

/// Wide (CJK) and accented names on Home never exceed the terminal width.
#[test]
fn wide_and_accented_names_fit_on_home() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan(
        "cjk",
        Some("世界世界世界世界世界世界世界世界世界世界世界世界"),
        "1.21.1",
    )?)?;
    s.create(&s.plan("acc", Some("Éléphant Ça Ñandú"), "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    for w in [40u16, 60, 120] {
        let screen = render(&mut app, w, 24)?;
        for line in screen.lines() {
            assert!(
                ratatui::text::Span::raw(line).width() <= usize::from(w),
                "{w}: {line}"
            );
        }
        assert!(screen.contains("世界"), "{screen}");
    }
    Ok(())
}

/// dev.10 review findings 1 and 2: one-time exceptions end with their
/// review; a single plan's pre-releases are approved in its confirmation.
#[test]
fn exceptions_end_with_their_review_and_single_plans_ask_for_approval()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, _rx) = app()?;
    open(&mut app, "fab");
    app.batch_how.insert(
        "fab".into(),
        work::BatchPolicy {
            policy: Some(ChannelPolicy::Alpha),
            allow: vec![tui_mc_core::content::Allowance::parse("sodium")?],
        },
    );
    app.batch_busy = Some("fab".into());
    let out = work::BatchOutcome {
        instance: "fab".into(),
        ids: vec!["JEI".into()],
        plans: vec![review_plan(tui_mc_core::content::Approval::Required)],
        conflicts: Vec::new(),
        policy: ChannelPolicy::PreferRelease,
    };
    app.open_review(out);
    assert!(matches!(app.dialog, Some(Dialog::Review(_))));
    key(&mut app, KeyCode::Esc);
    assert!(app.dialog.is_none());
    assert!(
        !app.batch_how.contains_key("fab"),
        "nothing outlives the review"
    );
    assert!(app.batch_busy.is_none());
    // A single plan with a pre-release to approve: listed, y required.
    app.confirm_plan(review_plan(tui_mc_core::content::Approval::Required));
    let Some(Dialog::Confirm {
        title,
        body,
        danger,
        ..
    }) = &app.dialog
    else {
        return Err("confirmation expected".into());
    };
    assert!(title.contains("Approve") && *danger, "{title}");
    assert!(
        body.iter().any(|l| l.contains("MEZZ 1.0 (beta)")),
        "{body:?}"
    );
    key(&mut app, KeyCode::Enter);
    assert!(app.dialog.is_some(), "Enter does not approve");
    key(&mut app, KeyCode::Char('n'));
    assert!(app.dialog.is_none());
    Ok(())
}

/// Opt-in (`PRISM_TUI_BENCH=1`): the per-key cost on Home with a few
/// instances (handling + rendering at 120x32), the launcher-controlled part
/// of the measured input latency.
#[test]
fn bench_home_key_handling() -> std::result::Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("PRISM_TUI_BENCH").is_none() {
        return Ok(());
    }
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    for i in 0..3 {
        s.create(&s.plan(&format!("m{i}"), Some(&format!("Metric {i}")), "1.21.1")?)?;
    }
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    for (w, h) in [(120u16, 20u16), (60, 32), (200, 60)] {
        let mut term = Terminal::new(TestBackend::new(w, h))?;
        let mut v = Vec::new();
        for n in 0..300 {
            key(
                &mut app,
                if n % 2 == 0 {
                    KeyCode::Down
                } else {
                    KeyCode::Up
                },
            );
            let t = Instant::now();
            term.draw(|f| draw::draw(f, &mut app))?;
            v.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        v.sort_by(f64::total_cmp);
        println!("BENCH draw home {w}x{h}: median {:.3} ms", v[150]);
    }
    {
        // Elimination: without notes; and the layout solver alone.
        let notes = std::mem::take(&mut app.notes);
        let mut term = Terminal::new(TestBackend::new(120, 32))?;
        let mut v = Vec::new();
        for _ in 0..300 {
            let t = Instant::now();
            term.draw(|f| draw::draw(f, &mut app))?;
            v.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        v.sort_by(f64::total_cmp);
        println!("BENCH draw home without notes: median {:.3} ms", v[150]);
        app.notes = notes;
        let area = ratatui::layout::Rect::new(0, 0, 120, 32);
        let t = Instant::now();
        for i in 0..300u16 {
            let [_a, _b, _c, _d, _e, _f, _g, _h, _i] = ratatui::layout::Layout::vertical([
                ratatui::layout::Constraint::Length(2 + (i % 2)),
                ratatui::layout::Constraint::Length(5),
                ratatui::layout::Constraint::Length(1),
                ratatui::layout::Constraint::Length(2),
                ratatui::layout::Constraint::Length(1),
                ratatui::layout::Constraint::Min(3),
                ratatui::layout::Constraint::Length(2),
                ratatui::layout::Constraint::Length(1),
                ratatui::layout::Constraint::Length(1),
            ])
            .areas(area);
        }
        println!(
            "BENCH 9-row layout, uncached: {:.3} ms each",
            t.elapsed().as_secs_f64() * 1000.0 / 300.0
        );
        let empty = TestBackend::new(120, 32);
        let mut term = Terminal::new(empty)?;
        let t = Instant::now();
        for _ in 0..300 {
            term.draw(|_| {})?;
        }
        println!(
            "BENCH empty frame (diff + swap only): {:.3} ms",
            t.elapsed().as_secs_f64() * 1000.0 / 300.0
        );
    }
    let mut term = Terminal::new(TestBackend::new(120, 32))?;
    for (label, route) in [
        ("home", nav::Route::Home),
        ("workspace", nav::Route::Workspace),
    ] {
        if route == nav::Route::Workspace {
            open(&mut app, "m0");
            settle(&mut app, &rx);
        }
        let (mut times, mut keys, mut draws) = (Vec::new(), Vec::new(), Vec::new());
        for n in 0..400 {
            let t = Instant::now();
            key(
                &mut app,
                if n % 2 == 0 {
                    KeyCode::Down
                } else {
                    KeyCode::Up
                },
            );
            let k = t.elapsed();
            term.draw(|f| draw::draw(f, &mut app))?;
            times.push(t.elapsed().as_secs_f64() * 1000.0);
            keys.push(k.as_secs_f64() * 1000.0);
            draws.push((t.elapsed() - k).as_secs_f64() * 1000.0);
        }
        for v in [&mut times, &mut keys, &mut draws] {
            v.sort_by(f64::total_cmp);
        }
        println!(
            "BENCH key+draw {label} (3 instances, 120x32): median {:.3} ms (key {:.3}, draw {:.3}), p95 {:.3} ms",
            times[200], keys[200], draws[200], times[380]
        );
    }
    Ok(())
}

/// A Fabric 1.20.1 instance `id` (installation record only) and minimal mod
/// JARs `names` (fabric.mod.json) in `dir`; returns the JAR paths.
fn fabric_instance_and_jars(
    app: &App,
    id: &str,
    dir: &std::path::Path,
    names: &[&str],
) -> std::result::Result<Vec<std::path::PathBuf>, Box<dyn std::error::Error>> {
    use std::io::Write;
    let s = store(app)?;
    s.create(&s.plan(id, None, "1.20.1")?)?;
    std::fs::write(
        s.root().join(id).join(".prism-installation.json"),
        serde_json::to_vec(&serde_json::json!({"schema":1,"loader":{
            "kind":"fabric","version":"0.16.10","stable":true,"minecraft":"1.20.1",
            "minimum_java":17,"overlay":{"id":"x","type":"release"}}}))?,
    )?;
    let mut out = Vec::new();
    for n in names {
        let path = dir.join(format!("{n}-1.0.jar"));
        let mut w = zip::ZipWriter::new(std::fs::File::create(&path)?);
        w.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
        w.write_all(format!(r#"{{"id":"{n}","version":"1.0"}}"#).as_bytes())?;
        w.finish()?;
        out.push(path);
    }
    Ok(out)
}
/// Import `path` from the Mods screen (`i`, the path, Enter).
fn import_from_mods(app: &mut App, path: &std::path::Path) {
    key(app, KeyCode::Char('2'));
    key(app, KeyCode::Char('i'));
    text(app, &path.to_string_lossy());
    key(app, KeyCode::Enter);
}
fn mod_files(app: &App) -> Vec<String> {
    app.content
        .as_ref()
        .map(|c| c.rows.iter().map(|r| r.filename.clone()).collect())
        .unwrap_or_default()
}

/// The reported bug: content installed while another screen is shown was
/// missing from Mods (an earlier list was reused) until a restart. Every
/// content-changing task now invalidates its instance's views when it ends:
/// a visible view is re-read at once, a hidden one when its screen opens.
#[test]
fn installed_content_appears_without_restarting()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (t, mut app, rx) = app()?;
    let jars = fabric_instance_and_jars(
        &app,
        "fab",
        t.path(),
        &["alpha", "beta", "gamma", "delta", "epsilon", "zeta"],
    )?;
    let s = store(&app)?;
    s.create(&s.plan("van", None, "1.20.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "fab");
    key(&mut app, KeyCode::Char('2'));
    settle(&mut app, &rx);
    assert!(mod_files(&app).is_empty(), "Mods read before installing");

    // 1. Installed while Browse is shown, then Mods: listed (was stale).
    import_from_mods(&mut app, &jars[0]);
    key(&mut app, KeyCode::Char('3'));
    settle(&mut app, &rx);
    assert!(app.content_stale, "hidden list marked stale");
    key(&mut app, KeyCode::Char('2'));
    settle(&mut app, &rx);
    assert_eq!(mod_files(&app), ["alpha-1.0.jar"]);
    assert!(render(&mut app, 120, 32)?.contains("alpha-1.0.jar"));

    // 2. Several installs while Mods is visible: listed with no key, and
    // the highlighted entry stays highlighted (by key, not position).
    import_from_mods(&mut app, &jars[1]);
    settle(&mut app, &rx);
    app.content_nav.selected = mod_files(&app)
        .iter()
        .position(|f| f == "beta-1.0.jar")
        .ok_or("beta")?;
    let scans = app.content_seq;
    // Two at once: when they overlap, the second is refused by the
    // instance's operation lock (nothing half-done); the list shows exactly
    // what was committed either way.
    import_from_mods(&mut app, &jars[2]);
    import_from_mods(&mut app, &jars[3]);
    settle(&mut app, &rx);
    let refused = app.notes.iter().any(|n| n.text.contains("holds the lock"));
    assert_eq!(
        mod_files(&app).len(),
        if refused { 3 } else { 4 },
        "{:?}",
        mod_files(&app)
    );
    // Either one wins the lock: retry both, one after the other (the one
    // already installed is refused as a duplicate).
    for jar in &jars[2..4] {
        import_from_mods(&mut app, jar);
        settle(&mut app, &rx);
    }
    assert_eq!(mod_files(&app).len(), 4, "{:?}", mod_files(&app));
    assert_eq!(
        mod_files(&app)
            .get(app.content_nav.selected)
            .map(String::as_str),
        Some("beta-1.0.jar"),
        "selection kept"
    );
    assert!(
        app.content_seq - scans <= 5,
        "one scan per completion at most, merged per event"
    );

    // 3. Overview counters follow (the import finishes while it is shown).
    import_from_mods(&mut app, &jars[4]);
    key(&mut app, KeyCode::Char('1'));
    settle(&mut app, &rx);
    let mods = |app: &App| {
        app.overview
            .as_ref()
            .and_then(|o| o.counts.iter().find(|c| c.0 == "overview.count.mods"))
            .map(|c| c.1)
    };
    assert_eq!(mods(&app), Some(5));

    // 4. Home during an install, then the same instance again.
    import_from_mods(&mut app, &jars[5]);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Home);
    settle(&mut app, &rx);
    open(&mut app, "fab");
    settle(&mut app, &rx);
    assert_eq!(mods(&app), Some(6));
    key(&mut app, KeyCode::Char('2'));
    settle(&mut app, &rx);
    assert_eq!(mod_files(&app).len(), 6);

    // 5. Disable and remove while visible: the list follows.
    app.content_nav.selected = 0;
    let first = mod_files(&app)[0].clone();
    key(&mut app, KeyCode::Char('e'));
    settle(&mut app, &rx);
    let row = |app: &App, f: &str| {
        app.content
            .as_ref()
            .and_then(|c| c.rows.iter().find(|r| r.filename.starts_with(f)).cloned())
    };
    let stem = first.trim_end_matches(".jar").trim_end_matches(".disabled");
    assert_eq!(row(&app, stem).map(|r| r.enabled), Some(false), "disabled");
    app.content_nav.selected = mod_files(&app)
        .iter()
        .position(|f| f.starts_with(stem))
        .ok_or("row")?;
    key(&mut app, KeyCode::Char('x'));
    key(&mut app, KeyCode::Char('y'));
    settle(&mut app, &rx);
    assert!(row(&app, stem).is_none(), "removed: {:?}", mod_files(&app));
    assert_eq!(mod_files(&app).len(), 5);

    // 6. A failed install lists nothing new and the list stays consistent.
    import_from_mods(&mut app, &t.path().join("missing.jar"));
    settle(&mut app, &rx);
    assert_eq!(mod_files(&app).len(), 5);
    Ok(())
}

/// Background results never reach another instance's views; an older
/// read finishing after a newer one is dropped; tasks of another instance
/// change nothing shown.
#[test]
fn refreshes_never_apply_to_the_wrong_instance_or_an_older_read()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (t, mut app, rx) = app()?;
    let jars = fabric_instance_and_jars(&app, "fab", t.path(), &["alpha"])?;
    let s = store(&app)?;
    s.create(&s.plan("van", None, "1.20.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "fab");
    key(&mut app, KeyCode::Char('2'));
    settle(&mut app, &rx);
    // Switching instances during an install: the other workspace's views
    // are untouched; the original instance shows it when reopened.
    import_from_mods(&mut app, &jars[0]);
    open(&mut app, "van");
    settle(&mut app, &rx);
    assert!(app.content.is_none() && !app.content_stale);
    open(&mut app, "fab");
    key(&mut app, KeyCode::Char('2'));
    settle(&mut app, &rx);
    assert_eq!(mod_files(&app), ["alpha-1.0.jar"]);
    // An older scan (sequence) is dropped, as is one of another instance.
    let mut old = app.content.clone().ok_or("view")?;
    old.rows.clear();
    app.apply_output(
        Output::Mods(app.content_seq - 1, Box::new(old.clone())),
        true,
        "",
    );
    assert_eq!(mod_files(&app).len(), 1, "older read dropped");
    old.instance = "van".into();
    app.apply_output(Output::Mods(app.content_seq, Box::new(old)), true, "");
    assert_eq!(mod_files(&app).len(), 1, "other instance dropped");
    app.apply_output(
        Output::Installed(
            app.installed_seq,
            "van".into(),
            ContentKind::Mod,
            Default::default(),
        ),
        true,
        "",
    );
    assert!(
        app.installed.as_ref().is_none_or(|i| i.0 == "fab"),
        "installed ids of another instance dropped"
    );
    // A change to another instance marks nothing here.
    app.content_changed("van", touch::MODS);
    assert!(!app.content_stale);
    // Only the affected kind: resource packs leave the Mods list alone;
    // shader packs mark the hidden shader list, re-read when it opens.
    key(&mut app, KeyCode::Char('1'));
    settle(&mut app, &rx);
    app.content_changed("fab", touch::PACKS);
    assert!(!app.content_stale, "Mods list unaffected by resource packs");
    app.content_changed("fab", touch::MODS);
    assert!(app.content_stale);
    app.content_changed("fab", touch::SHADERS);
    assert!(app.shaders_stale);
    let seq = app.shaders_seq;
    key(&mut app, KeyCode::Char('4'));
    assert!(
        !app.shaders_stale && app.shaders_seq == seq + 1,
        "re-read once"
    );
    settle(&mut app, &rx);
    // Resource packs (5): the same list screen, its own kind.
    key(&mut app, KeyCode::Char('5'));
    settle(&mut app, &rx);
    assert_eq!(
        app.content.as_ref().map(|c| c.kind),
        Some(ContentKind::ResourcePack)
    );
    let seq = app.content_seq;
    app.content_changed("fab", touch::PACKS);
    app.flush_refreshes();
    assert_eq!(app.content_seq, seq + 1, "visible list re-read at once");
    Ok(())
}

/// Failed, cancelled and partially successful content tasks invalidate
/// what they may have committed; a partial batch drops exactly the
/// committed kinds' projects from the selection.
#[test]
fn failed_cancelled_and_partial_batches_invalidate_and_finish_their_selection()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("fab", None, "1.20.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "fab");
    key(&mut app, KeyCode::Char('2'));
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Char('3')); // Browse shown: Mods hidden
    settle(&mut app, &rx);
    // Cancelled and failed tasks that change mods: Mods is re-read later.
    for err in [
        tui_mc_core::Error::Cancelled,
        tui_mc_core::Error::Invalid("x".into()),
    ] {
        app.content_stale = false;
        app.spawn(
            "Apply mod changes to fab",
            Some("fab".into()),
            false,
            false,
            move |_, _, _| async move { Err(err) },
        );
        app.touches(touch::MODS);
        settle(&mut app, &rx);
        assert!(
            app.content_stale,
            "invalidated after a failure or cancellation"
        );
    }
    // Partial batch: mods committed, resource packs failed.
    for (p, kind) in [("p1", ContentKind::Mod), ("p2", ContentKind::ResourcePack)] {
        app.selection.add(
            "fab",
            selection::QueueItem {
                project_id: p.into(),
                slug: p.into(),
                title: p.into(),
                kind,
                version: None,
                added: 0,
                stale: None,
            },
        )?;
    }
    app.spawn(
        "Install batch of 2 into fab",
        Some("fab".into()),
        true,
        false,
        |_, _, _| async move {
            Err(tui_mc_core::Error::Partial {
                applied: vec!["mod".into()],
                failed: Box::new(tui_mc_core::Error::Invalid("resource pack failed".into())),
            })
        },
    );
    let id = app.last_spawned.ok_or("spawned")?;
    app.touches(touch::MODS | touch::PACKS);
    if let Some(t) = app.tasks.iter_mut().find(|t| t.id == id) {
        t.resume = Some(Resume::Batch {
            instance: "fab".into(),
            plans: Vec::new(),
            ids: vec!["p1".into(), "p2".into()],
        });
    }
    app.batch_busy = Some("fab".into());
    app.batch_task = Some(id);
    app.content_stale = false;
    settle(&mut app, &rx);
    let left: Vec<&str> = app
        .selection
        .items("fab")
        .iter()
        .map(|i| i.project_id.as_str())
        .collect();
    assert_eq!(left, ["p2"], "the committed mod left the selection");
    assert!(app.content_stale, "Mods re-read when opened");
    Ok(())
}

/// Text size is the terminal's font: no setting pretends to change it.
/// Appearance explains the running terminal's own zoom (Konsole, tmux, SSH
/// or another terminal) in lines that fit the panel, in each language.
#[test]
fn appearance_explains_terminal_zoom_instead_of_a_fake_text_size_setting()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use settings_ui::{TerminalEnv, text_size_help};
    let konsole = TerminalEnv {
        konsole: true,
        ..Default::default()
    };
    let envs = [
        konsole.clone(),
        TerminalEnv {
            konsole: true,
            tmux: true,
            ssh: false,
        },
        TerminalEnv {
            ssh: true,
            ..Default::default()
        },
        TerminalEnv::default(),
    ];
    for lang in 0..i18n::LOCALES.len() {
        i18n::set(lang);
        for env in &envs {
            for line in text_size_help(env) {
                assert!(
                    ratatui::text::Span::raw(line).width() <= 66,
                    "fits the panel at 100 columns: {line}"
                );
            }
        }
    }
    i18n::set(0);
    let k = text_size_help(&konsole).join("\n");
    assert!(k.contains("Ctrl++") && k.contains("Ctrl+0") && k.contains("Edit Current Profile"));
    assert!(
        text_size_help(&envs[1]).join(" ").contains("tmux"),
        "tmux first"
    );
    assert!(text_size_help(&envs[2]).join(" ").contains("SSH"));
    // Appearance keeps exactly its three working settings (no Text size
    // row with an action); the help is shown below them.
    let (_t, mut app, _rx) = app()?;
    app.open_settings(1);
    let rows = app.settings_rows();
    let acts: Vec<&str> = rows
        .iter()
        .filter(|r| r.act.is_some())
        .map(|r| r.label.as_str())
        .collect();
    assert_eq!(acts, ["Theme", "Borders", "Display density"], "{acts:?}");
    assert!(render(&mut app, 100, 30)?.contains("Text size is your terminal's font size."));
    Ok(())
}

/// dev.12: Settings › Minecraft defaults and Instance settings edit the
/// launch settings: staged edits, apply/discard, leaving asks first, a
/// value changed elsewhere is never overwritten, values survive restarts.
#[test]
fn launch_settings_are_staged_validated_and_saved()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use tui_mc_core::launch_edit::LaunchField;
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("inst", None, "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    // Global defaults: Settings, category Minecraft defaults, rows.
    app.route = nav::Route::Home;
    app.open_settings(settings_ui::CAT_DEFAULTS);
    settle(&mut app, &rx);
    assert!(
        app.launch_editor.is_some(),
        "editor loaded in the background"
    );
    key(&mut app, KeyCode::Enter); // focus the rows
    let row = |app: &mut App, f: LaunchField| {
        if let Some(e) = app.launch_editor.as_mut() {
            e.nav.selected = LaunchField::ALL.iter().position(|x| *x == f).unwrap_or(0);
        }
    };
    row(&mut app, LaunchField::MaxRam);
    key(&mut app, KeyCode::Enter);
    for _ in 0..8 {
        key(&mut app, KeyCode::Backspace);
    }
    text(&mut app, "6G");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.unsaved_edits(), 1, "staged, not saved");
    let screen = render(&mut app, 120, 32)?;
    assert!(
        screen.contains("6144 MiB") && screen.contains("unsaved"),
        "{screen}"
    );
    // Invalid input is explained, nothing staged.
    row(&mut app, LaunchField::Width);
    key(&mut app, KeyCode::Enter);
    text(&mut app, "wide");
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.unsaved_edits(), 1);
    // Leaving Settings asks: stay keeps the edit; apply saves it.
    key(&mut app, KeyCode::Esc); // rows → categories
    key(&mut app, KeyCode::Esc);
    assert!(
        matches!(app.dialog, Some(Dialog::Leave { .. })),
        "asked first"
    );
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.route, nav::Route::Settings);
    assert_eq!(app.unsaved_edits(), 1, "stay keeps the edit");
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('a'));
    assert_eq!(
        app.route,
        nav::Route::Home,
        "applied, then left: {:?}",
        app.notes.iter().map(|n| n.text.clone()).collect::<Vec<_>>()
    );
    let config = tui_mc_core::config::Config::load(&app.paths.config_file())?;
    assert_eq!(config.launch.max_ram_mib, 6144);
    // Instance settings: overrides inherit the global value until set.
    open(&mut app, "inst");
    key(&mut app, KeyCode::Char(','));
    settle(&mut app, &rx);
    let max = |app: &App| {
        app.launch_editor
            .as_ref()
            .map(|e| (e.shown(LaunchField::MaxRam), e.value(LaunchField::MaxRam).1))
    };
    assert_eq!(
        max(&app),
        Some(("6144 MiB".into(), launch_ui::Source::Global)),
        "inherited"
    );
    row(&mut app, LaunchField::JvmArgs);
    key(&mut app, KeyCode::Enter);
    text(&mut app, "-XX:+UseG1GC -Dnote='a b'");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('a'));
    settle(&mut app, &rx);
    let launch = std::fs::read_to_string(s.root().join("inst/launch.toml"))?;
    let eff = config.launch.clone().overlay(&launch)?;
    assert_eq!(eff.jvm_args, ["-XX:+UseG1GC", "-Dnote=a b"]);
    assert_eq!(eff.max_ram_mib, 6144, "inherited value untouched");
    // A value changed elsewhere after staging: refused, nothing written.
    row(&mut app, LaunchField::JvmArgs);
    key(&mut app, KeyCode::Char('r')); // stage "inherit"
    std::fs::write(
        s.root().join("inst/launch.toml"),
        "jvm_args = [\"-XX:+UseZGC\"]\n",
    )?;
    key(&mut app, KeyCode::Char('a'));
    assert!(
        app.notes
            .back()
            .is_some_and(|n| n.text.contains("changed elsewhere")),
        "{:?}",
        app.notes.back().map(|n| &n.text)
    );
    assert!(std::fs::read_to_string(s.root().join("inst/launch.toml"))?.contains("UseZGC"));
    // Discard, then leaving the tab with staged edits asks first.
    key(&mut app, KeyCode::Char('d'));
    assert_eq!(app.unsaved_edits(), 0);
    row(&mut app, LaunchField::Fullscreen);
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(app.unsaved_edits(), 1);
    key(&mut app, KeyCode::Char('1'));
    assert!(matches!(app.dialog, Some(Dialog::Leave { .. })));
    key(&mut app, KeyCode::Char('d'));
    assert_eq!(app.tab, Tab::Overview, "discarded, then left");
    // Restart: a new session reads the saved values.
    let (tx, rx2) = sync_channel(QUEUE);
    let mut again = start(&app.paths, theme::Overrides::default(), tx)?;
    again.route = nav::Route::Workspace;
    open(&mut again, "inst");
    key(&mut again, KeyCode::Char(','));
    settle(&mut again, &rx2);
    assert_eq!(
        again
            .launch_editor
            .as_ref()
            .map(|e| e.shown(LaunchField::JvmArgs)),
        Some("-XX:+UseZGC".into())
    );
    assert_eq!(
        again
            .launch_editor
            .as_ref()
            .map(|e| e.shown(LaunchField::MaxRam)),
        Some("6144 MiB".into())
    );
    Ok(())
}

/// dev.12 independent review of dev.11: findings F1–F11 and S3.
#[test]
fn dev11_review_findings_stay_fixed() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let (t, mut app, rx) = app()?;
    let s = store(&app)?;
    for id in ["sh", "b"] {
        s.create(&s.plan(id, None, "1.20.1")?)?;
    }
    let sp = t
        .path()
        .join("root/data/instances/sh/minecraft/shaderpacks/Pack/shaders");
    std::fs::create_dir_all(&sp)?;
    std::fs::write(sp.join("final.fsh"), "#define QUALITY 2 // [1 2 3]\n")?;
    std::fs::write(sp.join("shaders.properties"), "screen=QUALITY\n")?;
    let rp = t
        .path()
        .join("root/data/instances/sh/minecraft/resourcepacks/Dark UI");
    std::fs::create_dir_all(&rp)?;
    std::fs::write(
        rp.join("pack.mcmeta"),
        br#"{"pack":{"pack_format":15,"description":"d"}}"#,
    )?;
    app.refresh_instances();
    settle(&mut app, &rx);
    // F1: an analysis finishing after switching instance is dropped.
    open(&mut app, "sh");
    key(&mut app, KeyCode::Char('4'));
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Enter); // Analyze Pack (result still queued)
    open(&mut app, "b");
    key(&mut app, KeyCode::Char('4'));
    settle(&mut app, &rx);
    assert!(app.editor.is_none(), "sh's editor never opens in b");
    // F6: shader selection is a content change (Shaders marked stale).
    open(&mut app, "sh");
    key(&mut app, KeyCode::Char('4'));
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Char('a')); // activate the highlighted pack
    key(&mut app, KeyCode::Char('2'));
    settle(&mut app, &rx);
    assert!(app.shaders_stale, "re-read when Shaders opens again");
    // F7: a pack-order listing for another workspace is dropped.
    key(&mut app, KeyCode::Char('5'));
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Char('o'));
    open(&mut app, "b");
    settle(&mut app, &rx);
    assert!(app.pack_order.is_none(), "no overlay of sh over b");
    // F3: planning again plans the review's own instance.
    app.selection.add(
        "sh",
        selection::QueueItem {
            project_id: "P1".into(),
            slug: "p1".into(),
            title: "p1".into(),
            kind: ContentKind::Mod,
            version: None,
            added: 0,
            stale: None,
        },
    )?;
    app.start_batch_for("sh".into());
    assert!(
        app.tasks
            .back()
            .is_some_and(|t| t.title == "Plan batch of 1 for sh"),
        "planned for sh while b is open"
    );
    app.batch_busy = None;
    settle(&mut app, &rx);
    app.batch_busy = None;
    // F2: a paused batch with a committed kind: its projects leave the
    // selection; cancelling it clears its one-time exceptions.
    app.batch_how
        .insert("sh".into(), work::BatchPolicy::default());
    app.spawn(
        "Install batch of 1 into sh",
        Some("sh".into()),
        true,
        false,
        |_, _, _| async move {
            Err(tui_mc_core::Error::Partial {
                applied: vec!["mod".into()],
                failed: Box::new(tui_mc_core::Error::Cancelled),
            })
        },
    );
    let id = app.last_spawned.ok_or("spawned")?;
    if let Some(task) = app.tasks.iter_mut().find(|x| x.id == id) {
        task.state = TaskState::Pausing;
        task.resume = Some(Resume::Batch {
            instance: "sh".into(),
            plans: Vec::new(),
            ids: vec!["P1".into()],
        });
    }
    settle(&mut app, &rx);
    assert!(
        app.tasks
            .iter()
            .any(|x| x.id == id && x.state == TaskState::Paused)
    );
    assert_eq!(
        app.selection.count("sh"),
        0,
        "the committed mod left the selection"
    );
    app.dialog = None;
    app.deferred.clear();
    app.tab = Tab::Tasks;
    app.focus = Focus::Main;
    app.tasks_all = true;
    app.task_nav.selected = app
        .visible_tasks()
        .iter()
        .position(|&i| app.tasks[i].id == id)
        .ok_or("listed")?;
    key(&mut app, KeyCode::Char('c'));
    assert!(
        !app.batch_how.contains_key("sh"),
        "exceptions end with the batch: {:?} {:?} {:?}",
        app.tasks
            .iter()
            .map(|x| (x.id, x.state.clone(), x.title.clone()))
            .collect::<Vec<_>>(),
        app.notes.back().map(|n| &n.text),
        (app.route, app.tab, app.task_nav.selected, id)
    );
    assert!(
        app.notes
            .back()
            .is_some_and(|n| n.text.contains("already been applied")),
        "{:?}",
        app.notes.back().map(|n| &n.text)
    );
    // F11: an update already applied is no longer announced.
    key(&mut app, KeyCode::Char('2'));
    settle(&mut app, &rx);
    if let Some(mut v) = app.content.clone() {
        v.rows.push(work::ModRow {
            key: "sodium".into(),
            title: "Sodium".into(),
            filename: "sodium-2.jar".into(),
            version: "2".into(),
            enabled: true,
            managed: true,
            dependency: false,
            pinned: false,
            state: None,
            required_by: Vec::new(),
            requires: Vec::new(),
            metadata: None,
        });
        let mut plan = review_plan(tui_mc_core::content::Approval::NotNeeded);
        plan.instance = v.instance.clone();
        plan.items.truncate(1);
        plan.items[0].slug = "sodium".into();
        plan.items[0].version_number = "2".into();
        if let Some(c) = app.content.as_mut() {
            c.updates = Some(plan);
        }
        app.apply_output(Output::Mods(app.content_seq, Box::new(v)), true, "");
        assert!(
            app.content.as_ref().is_some_and(|c| c.updates.is_none()),
            "applied update dropped"
        );
    }
    // F4: a late preview of another file is dropped.
    app.route = nav::Route::Create;
    app.create.path = TextInput::with("b.mrpack");
    app.create.preview = create::Load::Loading;
    app.apply_output(
        Output::CreatePreview("a.mrpack".into(), Ok(vec!["a".into()])),
        true,
        "",
    );
    assert!(
        matches!(app.create.preview, create::Load::Loading),
        "a's preview is not b's"
    );
    // F8: another creation finishing never wipes the form being typed.
    app.create.name = TextInput::with("typing");
    app.apply_output(Output::Created("other".into(), "done".into()), true, "");
    assert_eq!(app.create.name.text(), "typing");
    assert_eq!(app.route, nav::Route::Create);
    // F9: clearing history never replaces a newer schema.
    let hpath = t.path().join("history.json");
    std::fs::write(&hpath, br#"{"schema":99,"records":[]}"#)?;
    let (mut h, _) = history::History::load(&hpath, 10);
    assert!(h.clear().is_err());
    assert_eq!(std::fs::read(&hpath)?, br#"{"schema":99,"records":[]}"#);
    // F10: a newer version's value survives this version's save.
    let cfg = t.path().join("cfg");
    std::fs::create_dir_all(&cfg)?;
    std::fs::write(
        cfg.join("tui.toml"),
        "theme = \"solarized-future\"\ndensity = \"compact\"\n",
    )?;
    let (before, _) = theme::load_prefs(&cfg);
    let mut changed = before;
    changed.density = theme::Density::Spacious;
    theme::save_changes(&cfg, changed, Some(before))?;
    let saved = std::fs::read_to_string(cfg.join("tui.toml"))?;
    assert!(
        saved.contains("theme = \"solarized-future\"") && saved.contains("spacious"),
        "{saved}"
    );
    // S3: a value containing a placeholder is never filled again.
    let line = i18n::tf(
        "settings.java.verified",
        &[
            ("major", &"{path}"),
            ("vendor", &"v"),
            ("arch", &"x"),
            ("path", &"/j"),
        ],
    );
    assert!(
        line.contains("Java {path} (v, x)") && line.ends_with("/j"),
        "{line}"
    );
    Ok(())
}

/// dev.12 review F5: a failed selection save reports once per change,
/// never on every key or progress tick.
#[test]
fn failed_selection_saves_are_reported_once_per_change()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let file = paths.data_dir.join("tui/selections.json");
    std::fs::create_dir_all(file.parent().ok_or("dir")?)?;
    std::fs::write(&file, br#"{"schema":99,"generation":1,"queues":{}}"#)?;
    let (tx, rx) = sync_channel(QUEUE);
    let mut app = start(&paths, theme::Overrides::default(), tx)?;
    settle(&mut app, &rx);
    app.selection.add(
        "x",
        selection::QueueItem {
            project_id: "P".into(),
            slug: "p".into(),
            title: "p".into(),
            kind: ContentKind::Mod,
            version: None,
            added: 0,
            stale: None,
        },
    )?;
    for _ in 0..50 {
        app.handle(Msg::Progress);
    }
    let n = app
        .notes
        .iter()
        .filter(|n| n.text.contains("Selection not saved"))
        .count();
    assert!(n <= 1, "{n} notes");
    assert_eq!(
        std::fs::read(&file)?,
        br#"{"schema":99,"generation":1,"queues":{}}"#
    );
    Ok(())
}

/// dev.12: Settings › Storage measures, previews and cleans the download
/// cache only, after a confirmation, never while tasks run.
#[test]
fn storage_cleanup_previews_confirms_and_removes_only_cache_files()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("inst", None, "1.21.1")?)?;
    let world = s.root().join("inst/minecraft/saves/World/level.dat");
    std::fs::create_dir_all(world.parent().ok_or("dir")?)?;
    std::fs::write(&world, "keep")?;
    let bucket = app.paths.cache_dir.join("objects/sha1/ab");
    std::fs::create_dir_all(&bucket)?;
    let old = std::time::SystemTime::now() - Duration::from_secs(3 * 3600);
    let obj = bucket.join(format!("ab{}", "9".repeat(38)));
    let part = bucket.join(format!("ab{}.part", "8".repeat(38)));
    for (p, n) in [(&obj, 1000usize), (&part, 500)] {
        std::fs::write(p, vec![1u8; n])?;
        std::fs::File::options()
            .write(true)
            .open(p)?
            .set_modified(old)?;
    }
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    app.open_settings(settings_ui::CAT_STORAGE);
    app.settings.rows_focus = true;
    let act = |app: &mut App, a: settings_ui::Act| {
        if let Some(p) = app.settings_rows().iter().position(|r| r.act == Some(a)) {
            app.settings.nav.selected = p;
            key(app, KeyCode::Enter);
        }
    };
    act(&mut app, settings_ui::Act::StoragePlan);
    settle(&mut app, &rx);
    let screen = render(&mut app, 120, 50)?;
    assert!(
        screen.contains("Files no instance uses") && screen.contains("Incomplete downloads"),
        "{screen}"
    );
    assert!(obj.exists(), "previewing removes nothing");
    // Refused while a task is paused.
    app.spawn(
        "Prepare/repair x",
        Some("x".into()),
        true,
        false,
        |_, _, c| async move {
            c.cancelled().await;
            Err(tui_mc_core::Error::Cancelled)
        },
    );
    let id = app.last_spawned.ok_or("spawned")?;
    if let Some(t) = app.tasks.iter_mut().find(|t| t.id == id) {
        t.state = TaskState::Paused;
    }
    act(&mut app, settings_ui::Act::CleanRun);
    assert!(
        app.dialog.is_none()
            && app
                .notes
                .back()
                .is_some_and(|n| n.text.contains("running or paused"))
    );
    if let Some(t) = app.tasks.iter_mut().find(|t| t.id == id) {
        t.cancel.cancel();
        t.state = TaskState::Cancelled;
    }
    settle(&mut app, &rx);
    // Confirmed: the two cache files go; the world and the instance stay.
    act(&mut app, settings_ui::Act::CleanRun);
    assert!(
        matches!(app.dialog, Some(Dialog::Confirm { .. })),
        "asks first"
    );
    key(&mut app, KeyCode::Char('y'));
    settle(&mut app, &rx);
    assert!(!obj.exists() && !part.exists());
    assert_eq!(std::fs::read_to_string(&world)?, "keep");
    assert!(
        app.notes.iter().any(|n| n.text.contains("2 files")),
        "{:?}",
        app.notes.back().map(|n| &n.text)
    );
    Ok(())
}

/// Write an overrides-only `.mrpack` (no downloads needed).
fn overrides_pack(
    path: &std::path::Path,
    version: &str,
    files: &[(&str, &[u8])],
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::fs::File::create(path)?);
    w.start_file(
        "modrinth.index.json",
        zip::write::SimpleFileOptions::default(),
    )?;
    w.write_all(
        serde_json::json!({"formatVersion":1,"game":"minecraft","versionId":version,
            "name":"Fixture Pack","files":[],"dependencies":{"minecraft":"1.20.1"}})
        .to_string()
        .as_bytes(),
    )?;
    for (n, b) in files {
        w.start_file(*n, zip::write::SimpleFileOptions::default())?;
        w.write_all(b)?;
    }
    w.finish()?;
    Ok(())
}

/// dev.12: modpack rollback (and the update preview) from the Overview:
/// previewed in full, applied only after `y`, stale previews refused,
/// user files and worlds kept, content views refreshed.
#[test]
fn modpack_rollback_is_previewed_confirmed_and_keeps_user_files()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use tui_mc_core::mrpack;
    let (t, mut app, rx) = app()?;
    let s = store(&app)?;
    let downloads = tui_mc_core::downloads::DownloadManager::new(app.paths.cache_dir.clone(), 2)?;
    let (p1, p2, p3) = (
        t.path().join("v1.mrpack"),
        t.path().join("v2.mrpack"),
        t.path().join("v3.mrpack"),
    );
    overrides_pack(
        &p1,
        "1.0",
        &[
            ("overrides/config/a.txt", b"a1"),
            ("overrides/config/b.txt", b"b1"),
        ],
    )?;
    overrides_pack(
        &p2,
        "2.0",
        &[
            ("overrides/config/a.txt", b"a2"),
            ("overrides/config/b.txt", b"b2"),
            ("overrides/config/c.txt", b"c"),
        ],
    )?;
    overrides_pack(
        &p3,
        "3.0",
        &[
            ("overrides/config/a.txt", b"a3"),
            ("overrides/config/b.txt", b"b2"),
        ],
    )?;
    let c = tui_mc_core::downloads::Cancellation::default();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    s.create(&s.plan("pk", None, "1.20.1")?)?;
    mrpack::mark_pending(&s, "pk")?;
    rt.block_on(mrpack::install(
        &s,
        &downloads,
        "pk",
        &mrpack::plan(&p1, &[], &c)?,
        None,
        &c,
    ))?;
    mrpack::clear_pending(&s, "pk")?;
    let up = mrpack::plan_update(&s, "pk", &p2, &[], &c)?;
    rt.block_on(mrpack::apply_update(&s, &downloads, "pk", &up, true, &c))?;
    let game = s.root().join("pk/minecraft");
    std::fs::write(game.join("config/b.txt"), b"user edit")?;
    std::fs::create_dir_all(game.join("saves/W"))?;
    std::fs::write(game.join("saves/W/level.dat"), b"world")?;
    app.refresh_instances();
    settle(&mut app, &rx);
    open(&mut app, "pk");
    settle(&mut app, &rx);
    let screen = render(&mut app, 120, 32)?;
    assert!(
        screen.contains("Fixture Pack 2.0") && screen.contains("b roll back"),
        "{screen}"
    );
    // `u`: a pack installed from a file has no update source.
    key(&mut app, KeyCode::Char('u'));
    assert!(
        app.notes
            .back()
            .is_some_and(|n| n.text.contains("local file"))
    );
    // `b`: the rollback is previewed; nothing changes before `y`.
    key(&mut app, KeyCode::Char('b'));
    settle(&mut app, &rx);
    let preview = render(&mut app, 120, 40)?;
    assert!(
        preview.contains("2.0 → 1.0") && preview.contains("Kept"),
        "{preview}"
    );
    assert_eq!(std::fs::read(game.join("config/a.txt"))?, b"a2");
    // Stale preview: the pack changed meanwhile (another process updated
    // it to 3.0): refused, nothing changed.
    let up3 = mrpack::plan_update(&s, "pk", &p3, &[], &c)?;
    rt.block_on(mrpack::apply_update(&s, &downloads, "pk", &up3, true, &c))?;
    key(&mut app, KeyCode::Char('y'));
    settle(&mut app, &rx);
    assert!(
        app.notes.iter().any(|n| n.text.contains("plan again")),
        "{:?}",
        app.notes.iter().map(|n| n.text.clone()).collect::<Vec<_>>()
    );
    assert_eq!(std::fs::read(game.join("config/a.txt"))?, b"a3");
    // A fresh rollback (3.0 → 2.0) applies; the user's edit and the world stay.
    app.dialog = None;
    app.deferred.clear();
    key(&mut app, KeyCode::Char('1'));
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Char('b'));
    settle(&mut app, &rx);
    key(&mut app, KeyCode::Char('y'));
    settle(&mut app, &rx);
    assert_eq!(
        std::fs::read(game.join("config/a.txt"))?,
        b"a2",
        "{:?}",
        app.notes.back().map(|n| &n.text)
    );
    assert_eq!(std::fs::read(game.join("config/b.txt"))?, b"user edit");
    assert_eq!(std::fs::read(game.join("saves/W/level.dat"))?, b"world");
    assert!(
        app.tasks
            .iter()
            .any(|t| t.title == "Roll back modpack of pk" && t.changes != 0),
        "a content change (views refreshed)"
    );
    Ok(())
}

/// dev.12: Home organization: sort modes, favorites, groups, icons and
/// manual order; persisted by instance id; names never inject escapes.
#[test]
fn home_organization_sorts_groups_and_persists()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let t = tempfile::tempdir()?;
    let paths = AppPaths::discover(Some(&t.path().join("root")))?;
    let (tx, rx) = sync_channel(QUEUE);
    let mut app = start(&paths, theme::Overrides::default(), tx)?;
    settle(&mut app, &rx);
    let s = store(&app)?;
    for (id, name, mc) in [
        ("alpha", "Alpha", "1.9"),
        ("beta", "Beta", "1.21.1"),
        ("gamma", "Gamma", "1.10"),
    ] {
        s.create(&s.plan(id, Some(name), mc)?)?;
    }
    // A hand-edited record with an escape sequence in its name.
    let rec = s.root().join("gamma/instance.toml");
    std::fs::write(
        &rec,
        std::fs::read_to_string(&rec)?.replace("name = \"Gamma\"", "name = \"Gamma\\u001b[2J\""),
    )?;
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    let order = |app: &App| -> Vec<String> {
        app.home_rows()
            .iter()
            .map(|&i| app.instances[i].id.clone())
            .collect()
    };
    // A damaged record (here an escape sequence in its name, refused by
    // the core) is reported; it never hides the other instances, and
    // nothing of it reaches the terminal.
    assert_eq!(order(&app), ["alpha", "beta"]);
    assert!(
        app.notes.iter().any(|n| n.text.contains("gamma")),
        "reported"
    );
    let screen = render(&mut app, 120, 36)?;
    assert!(!screen.contains('\u{1b}'), "{screen}");
    std::fs::write(
        &rec,
        std::fs::read_to_string(&rec)?.replace("Gamma\\u001b[2J", "Gamma"),
    )?;
    app.refresh_instances();
    settle(&mut app, &rx);
    assert_eq!(order(&app), ["alpha", "beta", "gamma"], "by name");
    // o: by Minecraft version (natural order: 1.21.1 > 1.10 > 1.9).
    key(&mut app, KeyCode::Char('o')); // manual
    key(&mut app, KeyCode::Char('o')); // version
    assert_eq!(order(&app), ["beta", "gamma", "alpha"]);
    assert!(render(&mut app, 120, 36)?.contains("by Minecraft version"));
    // f: favorites first; m: groups next (ungrouped last).
    app.home_nav.selected = 2; // alpha
    key(&mut app, KeyCode::Char('f'));
    assert_eq!(order(&app)[0], "alpha");
    app.home_nav.selected = order(&app).iter().position(|x| x == "gamma").ok_or("g")?;
    key(&mut app, KeyCode::Char('m'));
    text(&mut app, "Modded");
    key(&mut app, KeyCode::Enter);
    assert_eq!(order(&app), ["alpha", "gamma", "beta"]);
    let screen = render(&mut app, 120, 36)?;
    assert!(
        screen.contains("★") && screen.contains("[Modded]"),
        "{screen}"
    );
    // i: an icon (built-in glyphs only; ASCII fallback).
    key(&mut app, KeyCode::Char('i'));
    assert!(render(&mut app, 120, 36)?.contains("◆"));
    app.theme.ascii = true;
    let ascii = render(&mut app, 120, 36)?;
    assert!(
        ascii.contains("* ") && !ascii.contains("◆") && !ascii.contains("★"),
        "{ascii}"
    );
    app.theme.ascii = false;
    // The filter matches groups too; every match is listed.
    key(&mut app, KeyCode::Char('/'));
    text(&mut app, "modded");
    key(&mut app, KeyCode::Enter);
    assert_eq!(order(&app), ["gamma"]);
    key(&mut app, KeyCode::Esc);
    // K/J: manual order starting from the order shown.
    app.home_nav.selected = order(&app).iter().position(|x| x == "beta").ok_or("b")?;
    key(&mut app, KeyCode::Char('K'));
    assert_eq!(app.org.sort, organize::SortMode::Manual);
    assert_eq!(
        app.home_rows()
            .get(app.home_nav.selected)
            .map(|&i| app.instances[i].id.as_str()),
        Some("beta"),
        "the moved instance stays highlighted"
    );
    // Mouse hits follow the order shown.
    render(&mut app, 120, 36)?;
    let (rect, pos) = *app.hit.home.first().ok_or("row")?;
    app.home_click(rect.x + 2, rect.y);
    assert_eq!(app.home_nav.selected, pos);
    // Restart: everything is kept, keyed by id (a rename keeps it).
    let shown = order(&app);
    std::fs::write(
        s.root().join("alpha/instance.toml"),
        std::fs::read_to_string(s.root().join("alpha/instance.toml"))?
            .replace("name = \"Alpha\"", "name = \"Renamed\""),
    )?;
    let (tx, rx2) = sync_channel(QUEUE);
    let mut again = start(&paths, theme::Overrides::default(), tx)?;
    settle(&mut again, &rx2);
    assert_eq!(order(&again), shown);
    assert!(again.org.favorites.contains("alpha") && again.org.groups.contains_key("gamma"));
    // A large list stays complete and ordered.
    for n in 0..300 {
        s.create(&s.plan(&format!("x{n:03}"), None, "1.20.1")?)?;
    }
    again.refresh_instances();
    settle(&mut again, &rx2);
    assert_eq!(again.home_rows().len(), 303);
    again.route = nav::Route::Home;
    render(&mut again, 80, 24)?;
    Ok(())
}

/// dev.12: the French interface (longer strings) renders every screen at
/// narrow and normal sizes without overflowing a line, and switching back
/// restores English at once.
#[test]
fn french_renders_every_screen_within_narrow_layouts()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("inst", Some("Instance française"), "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    i18n::set(i18n::find("fr").ok_or("fr")?);
    let fits = |screen: &str, w: u16| {
        screen
            .lines()
            .all(|l| ratatui::text::Span::raw(l).width() <= usize::from(w))
    };
    for (w, h) in [(50u16, 16u16), (80, 24), (120, 32)] {
        app.route = nav::Route::Home;
        let home = render(&mut app, w, h)?;
        assert!(fits(&home, w), "{w}x{h} home:\n{home}");
        open(&mut app, "inst");
        for e in 0..nav::ENTRIES.len() {
            app.enter_entry(e);
            settle(&mut app, &rx);
            let screen = render(&mut app, w, h)?;
            assert!(fits(&screen, w), "{w}x{h} entry {e}:\n{screen}");
        }
        app.dialog = None;
        app.route = nav::Route::Home;
        for c in 0..settings_ui::CATEGORIES.len() {
            app.open_settings(c);
            settle(&mut app, &rx);
            let screen = render(&mut app, w, h)?;
            assert!(fits(&screen, w), "{w}x{h} settings {c}:\n{screen}");
        }
        app.dialog = None;
        app.route = nav::Route::Home;
        app.help = true;
        assert!(fits(&render(&mut app, w, h)?, w));
        app.help = false;
    }
    app.route = nav::Route::Home;
    assert!(render(&mut app, 120, 32)?.contains("Vos instances"));
    i18n::set(0);
    assert!(render(&mut app, 120, 32)?.contains("Your instances"));
    Ok(())
}

/// Opt-in (`PRISM_TUI_BENCH=1`): Home with 300 instances, favorites and
/// groups: rows (filter + sort) and one full Home draw at 120x32.
#[test]
fn bench_home_large_list() -> std::result::Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("PRISM_TUI_BENCH").is_none() {
        return Ok(());
    }
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    for n in 0..300 {
        s.create(&s.plan(
            &format!("i{n:03}"),
            Some(&format!("Instance {n}")),
            "1.21.1",
        )?)?;
    }
    app.refresh_instances();
    settle(&mut app, &rx);
    for n in (0..300).step_by(7) {
        app.org.favorites.insert(format!("i{n:03}"));
        app.org
            .groups
            .insert(format!("i{:03}", n + 1), format!("G{}", n % 5));
    }
    app.org.sort = organize::SortMode::Version;
    app.route = nav::Route::Home;
    let mut term = Terminal::new(TestBackend::new(120, 32))?;
    let (mut rows, mut draws) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        let t0 = Instant::now();
        let r = app.home_rows();
        rows.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(r.len(), 300);
        let t1 = Instant::now();
        term.draw(|f| draw::draw(f, &mut app))?;
        draws.push(t1.elapsed().as_secs_f64() * 1000.0);
    }
    let med = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    println!(
        "BENCH home 300 instances: rows median {:.3} ms, draw median {:.3} ms",
        med(&mut rows),
        med(&mut draws)
    );
    Ok(())
}

/// dev.13 review F6 and F8: long pasted arguments are never cut silently,
/// and a global change that would break an instance's own settings is
/// refused, naming it.
#[test]
fn long_input_and_instance_breaking_global_edits_are_refused()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    use tui_mc_core::launch_edit::LaunchField;
    let mut input = TextInput::default();
    let aikar = "-XX:+UseG1GC ".repeat(80); // about 1 KiB: accepted whole
    input.paste(&aikar);
    assert_eq!(input.text(), aikar);
    assert!(!input.truncated());
    input.paste(&"x".repeat(widgets::MAX_INPUT));
    assert!(input.truncated(), "over the limit: flagged");
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("big", None, "1.21.1")?)?;
    std::fs::write(
        s.root().join("big/launch.toml"),
        "min_ram_mib = 4096\nmax_ram_mib = 8192\n",
    )?;
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    app.open_settings(settings_ui::CAT_DEFAULTS);
    settle(&mut app, &rx);
    // The instance sets its own maximum: lowering the global one is fine.
    if let Some(e) = app.launch_editor.as_mut() {
        e.stage(LaunchField::MaxRam, LaunchField::MaxRam.parse("1G")?);
    }
    assert!(app.apply_launch_edits());
    // Removing the instance's maximum: it inherits 1 GiB, below its 4 GiB
    // minimum... the global edit that causes this is refused instead.
    std::fs::write(s.root().join("big/launch.toml"), "min_ram_mib = 4096\n")?;
    app.launch_editor = None;
    app.open_settings(settings_ui::CAT_DEFAULTS);
    settle(&mut app, &rx);
    if let Some(e) = app.launch_editor.as_mut() {
        e.stage(LaunchField::MaxRam, LaunchField::MaxRam.parse("2G")?);
    }
    assert!(!app.apply_launch_edits(), "refused");
    assert!(
        app.notes.back().is_some_and(|n| n.text.contains("big")),
        "{:?}",
        app.notes.back().map(|n| &n.text)
    );
    Ok(())
}

/// dev.13: Report a bug: a sanitized report is previewed (no instance
/// names by default), exported to a new file only, names only after a
/// confirmation, and the tracker is never guessed.
#[test]
fn bug_report_is_previewed_exported_and_private_by_default()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("secret-base", Some("Secret Base"), "1.21.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    app.route = nav::Route::Home;
    key(&mut app, KeyCode::Char('b'));
    settle(&mut app, &rx);
    let body = match &app.dialog {
        Some(Dialog::BugReport { body }) => body.join("\n"),
        _ => return Err("no report shown".into()),
    };
    assert!(
        body.contains("1.21.1 · vanilla") && body.contains("Report format"),
        "{body}"
    );
    assert!(!body.contains("Secret Base") && !body.contains("secret-base"));
    // Export: a new file; an existing one is never replaced.
    let out = t.path().join("report.txt");
    key(&mut app, KeyCode::Char('e'));
    if let Some(Dialog::Input { input, .. }) = app.dialog.as_mut() {
        *input = TextInput::with(&out.display().to_string());
    }
    key(&mut app, KeyCode::Enter);
    let written = std::fs::read_to_string(&out)?;
    assert!(written.contains("Report format") && !written.contains("Secret Base"));
    app.dialog = Some(Dialog::BugReport { body: vec![] });
    key(&mut app, KeyCode::Char('e'));
    if let Some(Dialog::Input { input, .. }) = app.dialog.as_mut() {
        *input = TextInput::with(&out.display().to_string());
    }
    key(&mut app, KeyCode::Enter);
    assert!(
        app.notes
            .back()
            .is_some_and(|n| n.text.contains("already exists"))
    );
    assert_eq!(std::fs::read_to_string(&out)?, written);
    // Names: only after the confirmation.
    app.dialog = Some(Dialog::BugReport { body: vec![] });
    key(&mut app, KeyCode::Char('n'));
    assert!(matches!(app.dialog, Some(Dialog::Confirm { .. })));
    key(&mut app, KeyCode::Char('y'));
    settle(&mut app, &rx);
    let named = match &app.dialog {
        Some(Dialog::BugReport { body }) => body.join("\n"),
        _ => return Err("no report shown".into()),
    };
    assert!(named.contains("Secret Base (secret-base)"), "{named}");
    key(&mut app, KeyCode::Char('o'));
    match super::about::repository() {
        // No repository configured: explained, nothing opened.
        None => assert!(
            app.notes
                .back()
                .is_some_and(|n| n.text.contains("not configured"))
        ),
        // The configured project page, only after a confirmation.
        Some(repo) => match &app.dialog {
            Some(Dialog::Confirm {
                pending: Pending::OpenUrl(url),
                ..
            }) => assert_eq!(url, &format!("{}/issues", repo.trim_end_matches('/'))),
            _ => return Err("the issue page must be confirmed first".into()),
        },
    }
    assert_eq!(
        super::about::repository().as_deref(),
        Some("https://github.com/issafalame-sudo/Tui-MC-luncher")
    );
    Ok(())
}

/// Game-file restriction: the TUI's own routes to the game files (Overview `p` prepare, `r`
/// repair) are refused by the core with the localized explanation, and
/// nothing is created; the task fails visibly instead of downloading.
#[test]
fn tui_preparation_and_repair_are_refused_with_a_localized_explanation()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (_t, mut app, rx) = app()?;
    let s = store(&app)?;
    s.create(&s.plan("meta", Some("Metadata only"), "1.20.1")?)?;
    app.refresh_instances();
    settle(&mut app, &rx);
    i18n::set(i18n::find("fr").unwrap_or(0));
    open(&mut app, "meta");
    for k in ['p', 'r'] {
        key(&mut app, KeyCode::Char(k));
        settle(&mut app, &rx);
        let note = app.notes.back().map(|n| n.text.clone()).unwrap_or_default();
        assert!(
            note.contains("Temporairement indisponible") && note.contains("possession"),
            "{k}: {note}"
        );
    }
    i18n::set(0);
    let root = s.root().join("meta");
    assert!(
        !root.join(".prism-installation.json").exists(),
        "nothing prepared"
    );
    assert!(
        !app.paths.cache_dir.join("objects").exists(),
        "nothing downloaded"
    );
    Ok(())
}
