//! The tile menu (Saturday list items 5 and 7, owner, 9 December 2026: "how
//! do you delete apps from the main screen"): the Menu button on a home tile
//! opens that tile's page in Tiles (Settings), where it is renamed, its row is
//! renamed, or it is removed from home after one question. The daemon writes
//! the files (`renameApp`, `renameRow`, `deleteApp`); here the offline link
//! records what was sent. Input is driven from inside the program.
//!
//!   cargo test -p tenfoot-ui --test tile_menu

mod common;

use launcher_core::apps::RowOrder;
use launcher_core::protocol::{Action, ConfigFile, DaemonMessage, UiMessage};
use slint::{ComponentHandle, Model};
use tenfoot_ui::IconsState;
use tenfoot_ui::app::AppRc;
use tenfoot_ui::core::input::KeyPress;
use tenfoot_ui::core::keyboard::KeyAct;
use tenfoot_ui::link::offline::Replies;

#[test]
fn tile_menu() {
    common::init();
    let replies = Replies::default();
    let app = tenfoot_ui::offline_app_with(Default::default(), common::SIZE, replies.clone()).expect("the window");
    common::settle();
    menu_on_a_tile_opens_its_page(&app);
    rename_the_tile_and_its_row(&app, &replies);
    a_name_must_fit(&app);
    move_along_the_row(&app);
    move_to_another_row(&app);
    order_the_row_by_use(&app);
    move_and_remove_the_row(&app);
    remove_asks_once(&app);
    back_goes_home(&app);
    menu_on_settings_does_nothing(&app);
    add_a_row_from_home(&app);
    the_recently_used_switch(&app);
    empty_rows_are_listed_and_changed(&app, &replies);
}

// ----- Helpers -----

fn act(app: &AppRc, action: Action) {
    app.borrow_mut().action(action);
    common::settle();
}

fn focused(app: &AppRc) -> String {
    app.borrow().focused().unwrap_or_default()
}

fn press(app: &AppRc, id: &str) {
    assert!(common::focus(app, id), "{id} can take the focus");
    common::settle();
    act(app, Action::Ok);
}

fn last_sent(app: &AppRc) -> Option<UiMessage> {
    app.borrow().sent().last().cloned()
}

fn status(app: &AppRc) -> (String, bool) {
    let a = app.borrow();
    let s = a.ui().global::<IconsState>();
    (s.get_status().to_string(), s.get_problem())
}

fn type_into(app: &AppRc, field: &str, text: &str) {
    press(app, field);
    assert!(app.borrow().keyboard_open(), "OK on {field} opens Tenfoot's keyboard");
    type_on_keyboard(app, text);
}

fn type_on_keyboard(app: &AppRc, text: &str) {
    let clear = app.borrow().keyboard().keys().into_iter().find(|k| k.act == KeyAct::Clear).expect("Clear").id;
    app.borrow_mut().click(&clear);
    for c in text.chars() {
        app.borrow_mut().key(&KeyPress::text(&c.to_string()));
    }
    let done = app.borrow().keyboard().keys().into_iter().find(|k| k.act == KeyAct::Done).expect("Done").id;
    app.borrow_mut().click(&done);
    common::settle();
}

fn view(app: &AppRc) -> String {
    app.borrow().ui().global::<IconsState>().get_view().to_string()
}

fn enter_code_if_asked(app: &AppRc) {
    // The sample's settings code (1234) protects changing apps.
    if app.borrow().current_screen() == "settings" {
        for digit in [Action::Digit1, Action::Digit2, Action::Digit3, Action::Digit4] {
            act(app, digit);
        }
    }
}

/// Home, with the focus on Stremio (the first tile of the Watch row).
fn menu_on_stremio(app: &AppRc) {
    act(app, Action::Home);
    assert!(common::focus(app, "tile-0-0"), "Stremio is the first tile");
    common::settle();
    act(app, Action::Menu);
    // Asked first, then the tile's page opens.
    enter_code_if_asked(app);
}

// ----- The menu -----

fn menu_on_a_tile_opens_its_page(app: &AppRc) {
    menu_on_stremio(app);
    assert_eq!(app.borrow().current_screen(), "icons");
    assert_eq!(focused(app), "icons-rename", "Rename comes first");
    let a = app.borrow();
    let s = a.ui().global::<IconsState>();
    assert_eq!((s.get_view().as_str(), s.get_tile().name.as_str()), ("menu", "Stremio"));
    assert_eq!(s.get_row_title(), "Watch", "the row it was chosen in");
}

/// A new name is said only once the daemon has saved it (code-quality
/// review #1); a refusal is shown instead. The answers are held back here so
/// the test sees the moment between.
fn rename_the_tile_and_its_row(app: &AppRc, replies: &Replies) {
    replies.push("renameApp", vec![]);
    type_into(app, "icons-rename", "  Films at home ");
    assert_eq!(last_sent(app), Some(UiMessage::RenameApp { app_id: "stremio".into(), name: "Films at home".into() }));
    assert_eq!(status(app), (String::new(), false), "nothing said before the answer");
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: ConfigFile::Rows });
    common::settle();
    assert_eq!(status(app), (String::new(), false), "a rows answer is not the name's answer");
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: ConfigFile::Apps });
    common::settle();
    assert_eq!(status(app), ("The tile is called Films at home now.".into(), false));

    replies.push("renameRow", vec![]);
    type_into(app, "icons-rename-row", "Evenings");
    assert_eq!(last_sent(app), Some(UiMessage::RenameRow { row_id: "watch".into(), title: "Evenings".into() }));
    assert_eq!(status(app), (String::new(), false), "nothing said before the answer");
    let refused = "The row was not renamed: rows.json could not be read.".to_string();
    app.borrow_mut().receive(DaemonMessage::Notice { message: refused.clone() });
    common::settle();
    assert_eq!(status(app), (refused, true), "the refusal is shown");

    replies.push("renameRow", vec![DaemonMessage::ConfigChanged { what: ConfigFile::Rows }]);
    type_into(app, "icons-rename-row", "Evenings");
    assert_eq!(status(app), ("The row is called Evenings now.".into(), false));
    // A notice with nothing waiting is not taken as a refusal.
    app.borrow_mut().receive(DaemonMessage::Notice { message: "The keyboard is ready.".into() });
    common::settle();
    assert_eq!(status(app), ("The row is called Evenings now.".into(), false), "an unrelated notice");
}

fn a_name_must_fit(app: &AppRc) {
    let before = app.borrow().sent().len();
    type_into(app, "icons-rename", "   ");
    assert_eq!(status(app), ("A name needs at least one letter.".into(), true));
    type_into(app, "icons-rename", &"n".repeat(41));
    assert!(status(app).1, "41 characters are refused");
    assert_eq!(app.borrow().sent().len(), before, "nothing sent");
}

// ----- Rows your way (Projectivy) -----

fn move_along_the_row(app: &AppRc) {
    let before = app.borrow().sent().len();
    press(app, "icons-move-left");
    assert_eq!(status(app), ("Stremio is already first in its row.".into(), false));
    assert_eq!(app.borrow().sent().len(), before, "nothing sent at the end of the row");
    press(app, "icons-move-right");
    // Review #2/#3/#8: relative, resolved by the daemon against rows.json.
    assert_eq!(
        last_sent(app),
        Some(UiMessage::MoveApp { app_id: "stremio".into(), row_id: "watch".into(), index: None, by: Some(1) })
    );
    assert_eq!(status(app), ("Stremio moved right.".into(), false), "said once the daemon answers");
    assert_eq!(focused(app), "icons-move-right", "OK again moves it on");
}

fn move_to_another_row(app: &AppRc) {
    press(app, "icons-move");
    assert_eq!(view(app), "move");
    assert_eq!(focused(app), "icons-to-row-0", "the first other row has the focus");
    let rows: Vec<String> = {
        let a = app.borrow();
        slint::Model::iter(&a.ui().global::<IconsState>().get_other_rows()).map(|t| t.to_string()).collect()
    };
    assert_eq!(rows, ["Make it yours"], "every row but its own");
    act(app, Action::Ok);
    assert_eq!(
        last_sent(app),
        Some(UiMessage::MoveApp { app_id: "stremio".into(), row_id: "make-it-yours".into(), index: None, by: None })
    );
    assert_eq!((view(app), focused(app)), ("menu".into(), "icons-move".into()));
    assert_eq!(status(app), ("Stremio is at the end of “Make it yours” now.".into(), false));

    press(app, "icons-move");
    act(app, Action::Back);
    assert_eq!((view(app), app.borrow().current_screen()), ("menu".into(), "icons"), "Back goes up to the menu");
    press(app, "icons-move");
    type_into(app, "icons-to-new-row", " Films ");
    assert_eq!(
        last_sent(app),
        Some(UiMessage::AddRow { title: "Films".into(), app_id: Some("stremio".into()) }),
        "a new row that starts with the tile"
    );
    assert_eq!((view(app), focused(app)), ("menu".into(), "icons-move".into()));
}

/// Order by use (owner, 9 December): the row's order is sent to the daemon
/// and shown chosen at once; the home screen re-sorts later (behaviour.rs).
fn order_the_row_by_use(app: &AppRc) {
    let most_used = || app.borrow().ui().global::<IconsState>().get_row_most_used();
    assert!(!most_used(), "a row starts in its own order");
    press(app, "icons-row-order-used");
    assert_eq!(last_sent(app), Some(UiMessage::SetRowOrder { row_id: "watch".into(), order: RowOrder::MostUsed }));
    assert!(most_used());
    assert_eq!(focused(app), "icons-row-order-used", "the choice keeps the focus");
    // Review #2: a row sorted by use has no own order to move tiles in.
    let before = app.borrow().sent().len();
    press(app, "icons-move-left");
    assert_eq!(status(app), ("This row is sorted by use; choose In my own order to move tiles.".into(), false));
    assert_eq!(app.borrow().sent().len(), before, "nothing sent");
    press(app, "icons-row-order-own");
    assert_eq!(last_sent(app), Some(UiMessage::SetRowOrder { row_id: "watch".into(), order: RowOrder::Own }));
    assert!(!most_used());
}

fn move_and_remove_the_row(app: &AppRc) {
    use tenfoot_ui::data::{Row, sample_rows};
    let before = app.borrow().sent().len();
    press(app, "icons-row-up");
    assert_eq!(status(app), ("This row is already at the top.".into(), false));
    assert_eq!(app.borrow().sent().len(), before);
    // Review #7: home hides an empty row, so it does not count as below.
    let mut rows = sample_rows();
    rows.truncate(1);
    rows.push(Row { id: "games".into(), title: "Games".into(), tiles: vec![], most_used: false });
    app.borrow_mut().set_rows_for_test(rows);
    common::settle();
    press(app, "icons-row-down");
    assert_eq!(status(app), ("This row is already at the bottom.".into(), false));
    assert_eq!(app.borrow().sent().len(), before, "nothing sent");
    app.borrow_mut().set_rows_for_test(sample_rows());
    common::settle();
    press(app, "icons-row-down");
    assert_eq!(
        last_sent(app),
        Some(UiMessage::MoveRow { row_id: "watch".into(), by: 1, past_hidden: true }),
        "from a tile, the daemon steps over the rows home hides"
    );
    assert_eq!(status(app), ("The row moved down.".into(), false));

    press(app, "icons-remove-row");
    assert_eq!((view(app), focused(app)), ("remove-row".into(), "icons-remove-row-no".into()), "the safe answer");
    act(app, Action::Ok);
    assert_eq!(view(app), "menu", "Keep it goes back to the menu");
    press(app, "icons-remove-row");
    press(app, "icons-remove-row-yes");
    assert_eq!(last_sent(app), Some(UiMessage::RemoveRow { row_id: "watch".into() }));
    assert_eq!(view(app), "menu");
    assert_eq!(status(app), ("The row “Watch” is removed. Its tiles are in “Make it yours” now.".into(), false));
}

fn add_a_row_from_home(app: &AppRc) {
    act(app, Action::Home);
    let add_row = app
        .borrow()
        .items()
        .iter()
        .map(|i| i.id.clone())
        .find(|id| id == "tile-1-1")
        .expect("the sample's Add a row tile");
    press(app, &add_row);
    enter_code_if_asked(app);
    assert_eq!(app.borrow().current_screen(), "icons");
    assert!(app.borrow().keyboard_open(), "Add a row asks for the row's name");
    type_on_keyboard(app, "Games");
    assert_eq!(last_sent(app), Some(UiMessage::AddRow { title: "Games".into(), app_id: None }));
    assert_eq!(view(app), "tiles", "all tiles, to choose one for the row");
    assert!(status(app).0.starts_with("The row “Games” is added at the bottom."), "{:?}", status(app));
    act(app, Action::Back);
    assert_eq!(app.borrow().current_screen(), "living-room", "Back goes home");
}

fn remove_asks_once(app: &AppRc) {
    press(app, "icons-remove");
    assert_eq!(focused(app), "icons-remove-no", "the safe answer has the focus");
    act(app, Action::Ok);
    assert_eq!(focused(app), "icons-rename", "Keep it goes back to the menu");
    press(app, "icons-remove");
    act(app, Action::Back);
    assert_eq!(app.borrow().current_screen(), "icons", "Back from the question stays in the menu");
    press(app, "icons-remove");
    press(app, "icons-remove-yes");
    assert_eq!(last_sent(app), Some(UiMessage::DeleteApp { app_id: "stremio".into() }));
    assert_eq!(app.borrow().current_screen(), "living-room", "removed: back home");
}

fn back_goes_home(app: &AppRc) {
    menu_on_stremio(app);
    act(app, Action::Back);
    assert_eq!(app.borrow().current_screen(), "living-room", "Back from a menu opened at home goes home");
    // Opened from Settings > Tiles, Back goes to all tiles.
    app.borrow_mut().show_view("icons", "");
    common::settle();
    press(app, "icons-tile-stremio");
    act(app, Action::Back);
    assert_eq!(app.borrow().current_screen(), "icons");
    assert_eq!(app.borrow().ui().global::<IconsState>().get_view(), "tiles");

    // One Back (design audit, 12 December): the page's Back at the top, no
    // second Back inside the lists, and it steps back one view like the
    // remote's Back.
    press(app, "icons-tile-stremio");
    let ids: Vec<String> = app.borrow().items().iter().map(|i| i.id.clone()).collect();
    assert!(!ids.iter().any(|i| i == "icons-back"), "no Back inside the menu's list: {ids:?}");
    press(app, "icons-move");
    assert_eq!(view(app), "move");
    press(app, "settings-back");
    assert_eq!((app.borrow().current_screen(), view(app)), ("icons", "menu".into()), "the page's Back: up to the menu");
    press(app, "settings-back");
    assert_eq!((app.borrow().current_screen(), view(app)), ("icons", "tiles".into()), "then to all tiles");
    press(app, "settings-back");
    assert_ne!(app.borrow().current_screen(), "icons", "on all tiles it leaves the page");
}

fn menu_on_settings_does_nothing(app: &AppRc) {
    act(app, Action::Home);
    let home = app.borrow().current_screen();
    let items = app.borrow().items();
    let settings = items.iter().map(|i| i.id.clone()).find(|i| i.contains("settings")).expect("a Settings item");
    assert!(common::focus(app, &settings));
    common::settle();
    act(app, Action::Menu);
    assert_eq!(app.borrow().current_screen(), home, "the Settings tile has no tile menu");
}

// ----- Settings > Tiles: the list of rows and the Recently used row -----

fn rows_listed(app: &AppRc) -> Vec<String> {
    app.borrow().ui().global::<IconsState>().get_rows().iter().map(|r| r.to_string()).collect()
}

/// The automatic Recently used row: off by default; its switch sends
/// `recentRow` and shows the answer at once.
fn the_recently_used_switch(app: &AppRc) {
    app.borrow_mut().show_view("icons", "");
    common::settle();
    assert!(!app.borrow().ui().global::<IconsState>().get_recent_on(), "off by default");
    press(app, "icons-recent");
    assert_eq!(last_sent(app), Some(UiMessage::RecentRow { on: true }));
    assert!(app.borrow().ui().global::<IconsState>().get_recent_on());
    assert!(status(app).0.contains("from the next time home opens"), "{:?}", status(app));
    assert_eq!(focused(app), "icons-recent", "the switch keeps the focus");
    act(app, Action::Ok);
    assert_eq!(last_sent(app), Some(UiMessage::RecentRow { on: false }));
}

/// Every row is listed, an empty one too, and can be renamed, moved and
/// removed (asked once, the safe answer focused) without a tile.
fn empty_rows_are_listed_and_changed(app: &AppRc, replies: &Replies) {
    use tenfoot_ui::data::{Row, sample_rows};
    // The offline link answers a change by reloading the sample rows, so the
    // empty row is put back after each one.
    let with_games = || {
        let mut rows = sample_rows();
        rows.push(Row { id: "games".into(), title: "Games".into(), tiles: vec![], most_used: false });
        app.borrow_mut().set_rows_for_test(rows);
        common::settle();
    };
    with_games();
    app.borrow_mut().show_view("icons", "");
    common::settle();
    let listed = rows_listed(app);
    assert_eq!(listed.len(), 3, "{listed:?}");
    assert_eq!(listed[2], "Games: no tiles yet");

    press(app, "icons-rows-2");
    assert_eq!((view(app), focused(app)), ("row".into(), "icons-rename-row".into()));
    assert_eq!(app.borrow().ui().global::<IconsState>().get_row_title(), "Games");
    replies.push("renameRow", vec![DaemonMessage::ConfigChanged { what: ConfigFile::Rows }]);
    type_into(app, "icons-rename-row", "Play");
    assert_eq!(last_sent(app), Some(UiMessage::RenameRow { row_id: "games".into(), title: "Play".into() }));
    assert_eq!(status(app), ("The row is called Play now.".into(), false));
    with_games();
    press(app, "icons-row-up");
    assert_eq!(
        last_sent(app),
        Some(UiMessage::MoveRow { row_id: "games".into(), by: -1, past_hidden: false }),
        "the list shows every row, so it moves one place"
    );
    press(app, "icons-row-order-used");
    assert_eq!(last_sent(app), Some(UiMessage::SetRowOrder { row_id: "games".into(), order: RowOrder::MostUsed }));
    // Review #6: the offline daemon has no row "games" and refuses; the menu
    // says so and does not show the order as chosen.
    let (said, problem) = status(app);
    assert!(problem && said.contains("was not changed"), "{said:?}");
    assert!(!app.borrow().ui().global::<IconsState>().get_row_most_used());

    press(app, "icons-remove-row");
    assert_eq!((view(app), focused(app)), ("remove-row".into(), "icons-remove-row-no".into()), "the safe answer");
    act(app, Action::Back);
    assert_eq!(view(app), "row", "Back from the question goes to the row");
    press(app, "icons-remove-row");
    act(app, Action::Ok);
    assert_eq!(view(app), "row", "Keep it goes to the row");
    with_games();
    act(app, Action::Back);
    assert_eq!((view(app), focused(app)), ("tiles".into(), "icons-rows-2".into()), "Back to the list, on the row");

    press(app, "icons-rows-2");
    press(app, "icons-remove-row");
    press(app, "icons-remove-row-yes");
    assert_eq!(last_sent(app), Some(UiMessage::RemoveRow { row_id: "games".into() }));
    assert_eq!(view(app), "tiles");
    assert!(status(app).0.starts_with("The row “Games” is removed."), "{:?}", status(app));

    press(app, "icons-add-row");
    assert!(app.borrow().keyboard_open(), "Add a row asks for the row's name");
    type_on_keyboard(app, "Music");
    assert_eq!(last_sent(app), Some(UiMessage::AddRow { title: "Music".into(), app_id: None }));
}

// ----- Review of 12 December 2026 -----

fn fresh(replies: &Replies) -> AppRc {
    common::init();
    let app = tenfoot_ui::offline_app_with(Default::default(), common::SIZE, replies.clone()).expect("the window");
    common::settle();
    app
}

/// #1: a change left unanswered when the daemon link drops is not waited
/// for again, so the next change's answer is said for the next change.
#[test]
fn a_dropped_link_forgets_an_unanswered_change() {
    let replies = Replies::default();
    let app = fresh(&replies);
    menu_on_stremio(&app);
    replies.push("renameApp", vec![]);
    type_into(&app, "icons-rename", "Films");
    assert_eq!(status(&app), (String::new(), false), "the rename waits for its answer");

    app.borrow_mut().link_lost();
    common::settle();
    replies.push("renameRow", vec![DaemonMessage::ConfigChanged { what: ConfigFile::Rows }]);
    type_into(&app, "icons-rename-row", "Evenings");
    assert_eq!(status(&app), ("The row is called Evenings now.".into(), false), "the row's answer is the row's");
}

/// #1: a notice that is not a tile or row refusal does not answer a change.
#[test]
fn an_unrelated_notice_is_not_a_refusal() {
    let replies = Replies::default();
    let app = fresh(&replies);
    menu_on_stremio(&app);
    replies.push("renameRow", vec![]);
    type_into(&app, "icons-rename-row", "Evenings");
    let keyboard = "The on-screen keyboard did not open.".to_string();
    app.borrow_mut().receive(DaemonMessage::Notice { message: keyboard });
    common::settle();
    assert_eq!(status(&app), (String::new(), false), "still waiting");
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: ConfigFile::Rows });
    common::settle();
    assert_eq!(status(&app), ("The row is called Evenings now.".into(), false));
}

/// #4: Remove in Tiles says the tile is off home only once the daemon has
/// removed it, and shows a refusal instead.
#[test]
fn remove_is_said_after_the_answer() {
    let replies = Replies::default();
    let app = fresh(&replies);
    let remove = |app: &AppRc| {
        app.borrow_mut().show_view("icons", "");
        common::settle();
        press(app, "icons-tile-stremio");
        press(app, "icons-remove");
        press(app, "icons-remove-yes");
        assert_eq!(last_sent(app), Some(UiMessage::DeleteApp { app_id: "stremio".into() }));
        assert_eq!(view(app), "tiles");
    };

    replies.push("deleteApp", vec![]);
    remove(&app);
    assert_eq!(status(&app), (String::new(), false), "nothing said before the answer");
    app.borrow_mut().receive(DaemonMessage::ConfigChanged { what: ConfigFile::Apps });
    common::settle();
    assert_eq!(status(&app), ("Stremio is off the home screen.".into(), false));

    replies.push("deleteApp", vec![]);
    remove(&app);
    let refused = "The app was not removed: rows.json could not be read".to_string();
    app.borrow_mut().receive(DaemonMessage::Notice { message: refused.clone() });
    common::settle();
    assert_eq!(status(&app), (refused, true), "the refusal is shown");
}

/// #10: the colour picker judges and shows a colour as the home tile draws
/// it. #767676 passes 4.5:1 with white only on its plain face; faded at rest
/// it does not, so the tile darkens it, and the picker says and shows that.
#[test]
fn the_colour_picker_shows_the_tile_as_drawn() {
    use launcher_core::apps::{IconSource, TileBackground};
    use launcher_core::icons::requests::Colors;
    use launcher_core::protocol::IconsReply;
    use launcher_core::skin::HexColor;

    let replies = Replies::default();
    let app = fresh(&replies);
    app.borrow_mut().show_view("icons", "colour");
    common::settle();
    let grey = HexColor::parse("#767676").expect("a colour");
    let white = HexColor::parse("#ffffff").expect("a colour");
    app.borrow_mut().receive(DaemonMessage::Icons {
        reply: IconsReply::Tile {
            app_id: "stremio".into(),
            source: IconSource::Custom,
            background: TileBackground::Auto,
            auto_colors: Colors { background: grey, foreground: white },
        },
    });
    common::settle();
    assert!(common::focus(&app, "icons-colour-auto"), "Automatic can take the focus");
    common::settle();

    let ui = app.borrow().ui().clone_strong();
    let s = ui.global::<IconsState>();
    let auto = s.get_swatches().row_data(0).and_then(|r| r.items.row_data(0)).expect("Automatic");
    let (face, label, worst) = tenfoot_ui::data::tile_as_drawn(&ui, slint::Color::from_rgb_u8(0x76, 0x76, 0x76));
    assert!(face.red() < 0x76, "the tile darkens #767676: {face:?}");
    assert_eq!((auto.face, auto.fg), (face, label), "the preview is the tile as drawn");
    assert!(worst >= 4.5, "the darkened face reads: {worst}");
    let check = s.get_check().to_string();
    assert!(check.starts_with("Readable") && !s.get_check_problem(), "{check}");

    // Second review of 12 December, #2: the same face on home, where the
    // skin's colours are on (a system screen switches them while it shows).
    app.borrow_mut().go_home(false);
    common::settle();
    assert!(!ui.global::<tenfoot_ui::Tokens>().get_system(), "home shows the skin");
    let at_home = tenfoot_ui::data::tile_as_drawn(&ui, slint::Color::from_rgb_u8(0x76, 0x76, 0x76));
    assert_eq!((face, label), (at_home.0, at_home.1), "the picker judged the tile as home draws it");
}
