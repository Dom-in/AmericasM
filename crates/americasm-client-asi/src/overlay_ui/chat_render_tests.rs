use super::*;

fn chat_ui() -> StandaloneOverlayUi {
    let mut ui = StandaloneOverlayUi::new("");
    ui.enter_world();
    ui
}

fn frame(ui: &mut StandaloneOverlayUi, size: (u32, u32)) -> Vec<u8> {
    let mut canvas = OverlayCanvas::new(1, 1);
    canvas.resize_physical(size.0, size.1);
    ui.render(&mut canvas, &InWorldHudSnapshot::default());
    canvas.pixels
}

fn long_line(end: &str) -> String {
    format!(
        "Linn Åström: {}Vi ses vid {end}",
        "Vägen över bron är stängd. ".repeat(4)
    )
}

#[test]
fn message_end_is_visible_across_dpi_and_narrow_windows() {
    for size in [(1280, 720), (960, 1440), (800, 2160), (360, 480)] {
        let draw = |end: &str| {
            let mut ui = chat_ui();
            ui.push_chat_line(long_line(end));
            frame(&mut ui, size)
        };
        assert!(
            draw("garaget") != draw("torget"),
            "missing final word at {size:?}"
        );
    }
}

#[test]
fn typing_shows_the_tail_without_trimming_what_is_sent() {
    let draw = |end: &str| {
        let mut ui = chat_ui();
        ui.chat_open = true;
        let message = format!("{}{end}", "W".repeat(MAX_CHAT_INPUT_LEN - 1));
        ui.on_paste(&message);
        let image = frame(&mut ui, (1280, 720));
        assert_eq!(ui.on_enter(), Some(OverlayCommand::SendChat(message)));
        image
    };
    assert!(draw("X") != draw("O"), "last typed character is invisible");
}

#[test]
fn lua_notification_keeps_its_final_word() {
    let draw = |end: &str| {
        let mut ui = chat_ui();
        ui.push_toast(long_line(end));
        frame(&mut ui, (1280, 720))
    };
    assert!(draw("garaget") != draw("torget"));
}

#[test]
fn scrolling_can_reach_earlier_lines_of_one_long_message() {
    let mut ui = chat_ui();
    ui.chat_open = true;
    ui.push_chat_line(format!("START{}END", "W".repeat(242)));
    let bottom = frame(&mut ui, (360, 300));
    for _ in 0..10 {
        ui.on_mouse_wheel(120);
    }
    assert!(
        frame(&mut ui, (360, 300)) != bottom,
        "cannot read beginning"
    );
    for _ in 0..10 {
        ui.on_mouse_wheel(-120);
    }
    assert!(frame(&mut ui, (360, 300)) == bottom);
}

#[test]
fn repeated_message_at_capacity_changes_visible_history() {
    let mut ui = chat_ui();
    for i in 0..MAX_CHAT_HISTORY {
        ui.push_chat_line(format!("Line {i}"));
    }
    let mut canvas = OverlayCanvas::new(1280, 720);
    let hud = InWorldHudSnapshot::default();
    assert!(ui.render_if_dirty(&mut canvas, &hud, false));
    assert!(!ui.render_if_dirty(&mut canvas, &hud, false));
    ui.push_chat_line(format!("Line {}", MAX_CHAT_HISTORY - 1));
    assert!(ui.render_if_dirty(&mut canvas, &hud, false));
    assert!(!ui.render_if_dirty(&mut canvas, &hud, false));
}

#[test]
fn utf8_typing_and_paste_follow_both_character_and_wire_limits() {
    let mut ui = chat_ui();
    ui.chat_open = true;
    let message = "Å".repeat(120);
    ui.on_paste(&message);
    assert_eq!(ui.chat_input, message);
    for _ in 0..10 {
        ui.on_text_char('Ö');
    }
    assert_eq!(ui.chat_input.len(), americasm_proto::MAX_STRING_LEN);
    ui.chat_select_all = true;
    ui.on_paste(&"a".repeat(500));
    assert_eq!(ui.chat_input.len(), MAX_CHAT_INPUT_LEN);
}

#[test]
fn new_session_drops_old_server_notifications_and_input_selection() {
    let mut ui = chat_ui();
    ui.chat_open = true;
    ui.chat_select_all = true;
    ui.push_toast("Previous server".into());
    ui.set_help_text("Previous action".into());
    ui.begin_loading("127.0.0.1:30125", "Other server");
    assert!(!ui.chat_select_all && ui.toasts.is_empty() && ui.help_text.is_none());
}

#[test]
fn reconnect_card_also_forgets_prior_chat() {
    let mut ui = chat_ui();
    ui.push_chat_line("Private to first server");
    ui.push_toast("Private to first server".into());
    ui.show_disconnect_card("first:1".into(), "First".into(), "Disconnected".into());
    assert!(ui.chat_history.is_empty() && ui.toasts.is_empty());
}

#[test]
fn help_prompt_keeps_the_last_instruction() {
    let draw = |end: &str| {
        let mut ui = chat_ui();
        ui.push_chat_line(long_line("garaget"));
        ui.set_help_text(long_line(end));
        frame(&mut ui, (960, 540))
    };
    assert!(draw("garaget") != draw("torget"));
}

#[test]
fn tall_help_leaves_chat_history_and_the_editable_prompt_on_screen() {
    for size in [(360, 300), (1280, 720)] {
        let draw = |message: &str, input: &str, instruction: &str| {
            let mut ui = chat_ui();
            ui.chat_open = true;
            ui.push_chat_line(message);
            ui.on_paste(input);
            ui.set_help_text(format!("{}{instruction}", "Help\n".repeat(40)));
            frame(&mut ui, size)
        };
        let original = draw("A", "B", "C");
        assert!(original != draw("X", "B", "C"), "missing chat at {size:?}");
        assert!(original != draw("A", "X", "C"), "missing input at {size:?}");
        assert!(
            original != draw("A", "B", "X"),
            "missing help tail at {size:?}"
        );
    }
}

#[test]
fn a_message_taller_than_the_window_keeps_its_sender_and_tail() {
    for open in [true, false] {
        let draw = |sender: &str, tail: &str| {
            let mut ui = chat_ui();
            ui.chat_open = open;
            ui.push_chat_line(format!("{sender}: {}{tail}", "W".repeat(174)));
            frame(&mut ui, (260, 208))
        };
        let original = draw("Linn", "Y");
        assert!(original != draw("Erik", "Y"), "missing sender, open={open}");
        assert!(original != draw("Linn", "X"), "missing tail, open={open}");
    }
}

#[test]
fn scrolling_reaches_every_row_of_a_message_with_a_gap() {
    // At this height the open chat fits exactly four rows.
    let pages = |changed: Option<usize>| {
        let mut ui = chat_ui();
        ui.chat_open = true;
        let mut rows = ["Linn", "1", "2", "3", "4", "5", "6", "7", "8"];
        if let Some(i) = changed {
            rows[i] = "X";
        }
        ui.push_chat_line(rows.join("\n"));
        let mut pages = Vec::new();
        for _ in 0..4 {
            pages.push(frame(&mut ui, (260, 208)));
            ui.on_mouse_wheel(120);
        }
        pages
    };
    let original = pages(None);
    for i in 0..9 {
        assert!(original != pages(Some(i)), "scroll skipped row {i}");
    }
}

#[test]
fn expired_help_leaves_no_gap_in_chat() {
    let mut ui = chat_ui();
    ui.push_chat_line("Message");
    let plain = frame(&mut ui, (1280, 720));
    ui.help_text = Some(("Expired".into(), Instant::now() - HELP_TEXT_LIFETIME));
    assert!(plain == frame(&mut ui, (1280, 720)));
}

#[test]
fn scrolling_remains_anchored_when_another_message_arrives() {
    let mut ui = chat_ui();
    ui.chat_open = true;
    for id in 0..MAX_CHAT_HISTORY {
        ui.push_chat_line(format!("Last word on line {id}"));
    }
    let size = (580, 300);
    frame(&mut ui, size);
    ui.on_mouse_wheel(120);
    let reading = frame(&mut ui, size);
    ui.push_chat_line(long_line("torget"));
    assert!(frame(&mut ui, size) == reading);
}

#[test]
fn closed_chat_shows_sender_and_tail_of_a_single_wide_message() {
    for size in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
        let draw = |sender: &str, end: &str| {
            let mut ui = chat_ui();
            let body = "W".repeat(MAX_CHAT_INPUT_LEN - 1);
            ui.push_chat_line(format!("{sender}: {body}{end}"));
            frame(&mut ui, size)
        };
        let original = draw("Linn Åström", "C");
        assert!(
            original != draw("Maja Östman", "C"),
            "missing sender at {size:?}"
        );
        assert!(
            original != draw("Linn Åström", "A"),
            "missing tail at {size:?}"
        );
    }
}

#[test]
fn newest_message_exceeding_twelve_wrapped_rows_keeps_the_sender() {
    // At 4K one 29-character group measures just over the row width.
    let body = vec!["@".repeat(29); 6].join(" ");
    assert_eq!(body.chars().count(), 179);
    for open in [false, true] {
        let draw = |sender: &str| {
            let mut ui = chat_ui();
            ui.chat_open = open;
            ui.push_chat_line(format!("{sender}: {body}"));
            frame(&mut ui, (3840, 2160))
        };
        assert!(
            draw("Linn Astrom") != draw("Maja Ostman"),
            "sender outside visible rows with open={open}"
        );
    }
}
