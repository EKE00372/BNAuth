use super::*;
use bnauth_adapters::export_file::Format;
use std::{path::PathBuf, sync::mpsc};

const FORMATS: [Format; 4] = [
    Format::WinAuth2Xml,
    Format::Group,
    Format::Full,
    Format::AliasJson,
];

#[test]
fn group_preview_counts_the_whole_saved_group_and_cancel_keeps_data_and_selection() {
    let mut ui = GroupUi::new();
    let original = ui.app.runtime.app.current.clone();
    let group = ui.app.model.groups[2].clone();
    ui.app.query = "星港#2037".into();
    let id = ui.app.visible_ids()[0];
    ui.app.selected.insert(id);
    ui.app.open_export(&ui.ctx, ExportTarget::Group(group.id));
    ui.advance(3);
    assert_eq!(ui.points("遊戲帳號").len(), 1);
    assert_eq!(ui.points("匯出此分組的驗證器，共 6 個。").len(), 1);
    assert_eq!(ui.points("分組名稱及組內排序會一併保存。").len(), 1);
    assert_eq!(ui.points("匯出").len(), 1);
    ui.click(ui.point("×"));
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.runtime.app.current, original);
    assert_eq!(ui.app.selected, BTreeSet::from([id]));
    assert_eq!(ui.app.group, original.unwrap().groups[0].id);
    assert_eq!(ui.app.query, "星港#2037");
}

fn export_ui() -> GroupUi {
    let mut ui = GroupUi::new();
    let mut vault = bnauth_core::VaultSnapshot::new_empty();
    crate::test_support::add_entry(
        &mut vault,
        0,
        "已保存的匯出標題",
        "已保存備註",
        "3132333435363738393031323334353637383930",
    );
    vault.authenticators[0].alias = "匯出A".into();
    ui.use_memory_vault(vault);
    ui.app.dialog = None;
    ui
}

#[test]
fn worker_failure_allows_renaming_and_retry_without_saving_the_vault() {
    let directory = export_directory();
    let mut ui = export_ui();
    ui.app.runtime.path = directory.join("BNAuth.bnauth");
    ui.app.open_export(
        &ui.ctx,
        ExportTarget::Xml(ui.app.model.entries[0].record.id),
    );
    ui.frame(Vec::new());
    let original = ui.app.runtime.app.current.clone();
    let error = bnauth_core::ErrorCode::DeleteFailed
        .manual_delete(r"C:\備份\.BNAuth-export-test.tmp")
        .to_string();
    let (tx, result) = mpsc::channel();
    ui.app.runtime.export_job = Some(result);
    assert!(ui.app.runtime.close_blocked());
    ui.app.runtime.close_requested = true;
    tx.send(Err(error.clone())).unwrap();
    ui.app.poll_runtime(&ui.ctx);
    assert!(!ui.app.runtime.close_requested);
    assert!(matches!(ui.app.dialog, Some(Dialog::Export(_))));
    assert!(!ui.app.runtime.close_blocked());

    ui.frame(Vec::new());
    assert_eq!(ui.points(&error).len(), 1);
    let editor = DialogEditor::ExportFilename.id();
    ui.ctx.memory_mut(|memory| memory.request_focus(editor));
    ui.frame(vec![
        egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        },
        egui::Event::Paste("retry".into()),
    ]);
    let path = directory.join("retry.xml");
    start_export(&mut ui, Format::WinAuth2Xml);
    assert!(!ui.ctx.read_response(editor).unwrap().enabled());
    assert!(ui.points(&error).is_empty());
    finish_export(&mut ui);
    assert!(ui.app.dialog.is_none());
    let xml = std::fs::read_to_string(&path).unwrap();
    assert!(xml.contains("已保存的匯出標題"));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(directory).unwrap();
    assert_eq!(ui.app.runtime.app.current, original);
    assert!(!ui.app.runtime.app.saving);
    assert_eq!(ui.app.runtime.sync_requests, 0);
}

fn finish_export(ui: &mut GroupUi) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while ui.app.runtime.export_job.is_some() {
        assert!(Instant::now() < deadline, "export did not finish");
        ui.app.poll_file_export(&ui.ctx);
        std::thread::yield_now();
    }
}

fn export_directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!("BNAuth-export-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&path).unwrap();
    path
}

fn start_export(ui: &mut GroupUi, format: Format) {
    ui.advance(3);
    if format == Format::AliasJson {
        assert!(ui.points("檔名").is_empty());
    } else {
        assert_eq!(ui.points(&format!(".{}", format.extension())).len(), 1);
    }
    assert!(ui.app.runtime.export_job.is_none());
    ui.click(ui.point("匯出"));
    assert!(ui.app.runtime.export_job.is_some());
}

#[test]
fn alias_export_reports_all_command_conflicts_without_replacing_the_file() {
    let directory = export_directory();
    let path = directory.join("alias.json");
    std::fs::write(&path, b"previous contents").unwrap();
    let mut source = bnauth_core::VaultSnapshot::new_empty();
    for (name, alias) in [
        ("甲", "abc"),
        ("乙", "-abc"),
        ("丙", "-"),
        ("丁", "-測試"),
        ("戊", "測試"),
    ] {
        crate::test_support::add_sample(&mut source, 0, name, "");
        source.authenticators.last_mut().unwrap().alias = alias.into();
    }
    source.validate().unwrap();
    let mut ui = GroupUi::new();
    ui.use_memory_vault(source.clone());
    ui.app.runtime.path = directory.join("BNAuth.bnauth");
    ui.app.open_export(&ui.ctx, ExportTarget::Aliases);
    start_export(&mut ui, Format::AliasJson);
    finish_export(&mut ui);
    ui.advance(3);
    let error = "以下別名無法用於 QQBot，請修改後再匯出。\n\
                 「甲」的別名「abc」與「乙」的別名「-abc」對應相同指令。\n\
                 「丙」的別名不能只有「-」。\n\
                 「丁」的別名「-測試」與「戊」的別名「測試」對應相同指令。";
    assert_eq!(ui.points(error).len(), 1);
    ui.click(ui.point("×"));
    assert!(ui.app.dialog.is_none());
    assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&source));
    assert_eq!(std::fs::read(&path).unwrap(), b"previous contents");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn read_only_exports_use_committed_memberships_without_saving() {
    let directory = export_directory();
    let mut ui = GroupUi::new();
    ui.app.runtime.path = directory.join("BNAuth.bnauth");
    ui.app.dialog = None;
    ui.app.open_export(&ui.ctx, ExportTarget::Aliases);
    assert!(ui.app.dialog.is_none(), "no aliases to export");

    let mut source = full_restore_ui_tests::source();
    source.authenticators[1].description = "alias-owner@example.invalid".into();
    source.group_memberships.push(bnauth_core::GroupMembership {
        group_id: source.groups[0].id,
        authenticator_id: source.authenticators[1].id,
        sort_order: 0,
    });
    for slot in 2..24 {
        crate::test_support::add_sample(&mut source, 0, &format!("驗證器 {slot:02}"), "私人備註");
    }
    source.authenticators[1].alias = "abc".into();
    source.authenticators[7].alias = "-ABC".into();
    source.authenticators[22].alias = "--abc".into();
    ui.use_memory_vault(source.clone());
    let alias_slots = [1, 7, 22];
    ui.app.runtime.path = directory.join("BNAuth.bnauth");
    ui.app.runtime.app.repository_state.growth_limited = true;
    ui.app.open_group_import(&ui.ctx);
    assert!(ui.app.dialog.is_none());
    ui.app.open_full_restore(&ui.ctx);
    assert!(matches!(ui.app.dialog, Some(Dialog::FullRestore(_))));
    ui.app.dialog = None;
    ui.app.runtime.app.repository_state.read_only = true;
    ui.app.open_full_restore(&ui.ctx);
    assert!(ui.app.dialog.is_none());
    for format in FORMATS {
        match format {
            Format::WinAuth2Xml => ui.app.open_export(
                &ui.ctx,
                ExportTarget::Xml(ui.app.model.entries[1].record.id),
            ),
            Format::Group => ui
                .app
                .open_export(&ui.ctx, ExportTarget::Group(ui.app.model.groups[1].id)),
            Format::Full => ui.app.open_export(&ui.ctx, ExportTarget::Full),
            Format::AliasJson => {
                ui.app.switch_group(ui.app.model.groups[2].id);
                ui.app.query = "查無結果".into();
                assert!(ui.app.visible_ids().is_empty());
                ui.app.open_export(&ui.ctx, ExportTarget::Aliases);
            }
        }
        assert!(matches!(ui.app.dialog, Some(Dialog::Export(_))));
        if format == Format::AliasJson {
            let path = ui.app.runtime.path.with_file_name("alias.json");
            // A directory at the fixed destination forces a real write failure.
            std::fs::create_dir(&path).unwrap();
            start_export(&mut ui, format);
            assert_eq!(ui.points("匯出全庫有別名的驗證器，共 3 個。").len(), 1);
            finish_export(&mut ui);
            assert!(matches!(ui.app.dialog, Some(Dialog::Export(_))));
            std::fs::remove_dir(&path).unwrap();
            std::fs::write(&path, b"previous contents").unwrap();
        }
        start_export(&mut ui, format);
        finish_export(&mut ui);
        assert!(ui.app.dialog.is_none(), "{} 匯出失敗", format.label());
        let path = directory
            .read_dir()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(path.extension().unwrap(), format.extension());
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        match format {
            Format::WinAuth2Xml => {
                let xml = std::str::from_utf8(&bytes).unwrap();
                assert!(xml.contains(&source.authenticators[1].name));
                assert!(xml.contains(&source.authenticators[1].description));
                assert!(!xml.contains(&source.authenticators[1].alias));
            }
            Format::Group => {
                let exported = bnauth_adapters::native::decode_group(&bytes).unwrap();
                // The fixture stores the two records in reverse group order.
                let mut expected = source.clone();
                expected.scope = "group".into();
                expected.groups = vec![source.groups[1].clone()].into();
                expected.groups[0].sort_order = 0;
                expected.authenticators.truncate(2);
                expected.authenticators.reverse();
                expected
                    .group_memberships
                    .retain(|link| link.group_id == source.groups[1].id);
                assert_eq!(exported, expected);
            }
            Format::Full => assert_eq!(bnauth_adapters::native::decode(&bytes).unwrap(), source),
            Format::AliasJson => {
                let json = std::str::from_utf8(&bytes).unwrap();
                assert!(!json.contains("previous contents"));
                let (clock, _) = json.split_once(r#""authenticators""#).unwrap();
                assert_eq!(
                    clock.split_whitespace().collect::<String>(),
                    r#"{"service_time_sync":{"battlenet":{"offset_ms":0}},"#
                );
                let mut rows = json.split(r#""secret""#).skip(1);
                for slot in alias_slots {
                    let record = &source.authenticators[slot];
                    let row = rows.next().unwrap();
                    assert!(row.contains(&record.secret.hex()));
                    assert!(row.contains(&format!(r#""name": "{}""#, record.name)));
                    assert!(row.contains(&format!(r#""alias": "{}""#, record.alias)));
                    assert!(!json.contains(&record.description));
                }
                assert!(rows.next().is_none());
                assert!(!json.contains(r#""description""#));
                assert!(!json.contains(&source.authenticators[0].name));
            }
        }
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&source));
        assert!(!ui.app.runtime.app.has_pending() && !ui.app.runtime.app.saving);
        assert!(ui.app.runtime.app.repository_state.read_only);
        assert_eq!(ui.app.runtime.sync_requests, 0);
    }
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn exports_use_the_clock_at_write_start_and_release_the_close_guard_after_writing() {
    let directory = export_directory();
    for format in FORMATS {
        let mut ui = export_ui();
        ui.app.runtime.path = directory.join("BNAuth.bnauth");
        let tx = ui.start_manual_sync();
        match format {
            Format::WinAuth2Xml => ui.app.open_export(
                &ui.ctx,
                ExportTarget::Xml(ui.app.model.entries[0].record.id),
            ),
            Format::Group => ui
                .app
                .open_export(&ui.ctx, ExportTarget::Group(ui.app.model.default_group())),
            Format::Full => ui.app.open_export(&ui.ctx, ExportTarget::Full),
            Format::AliasJson => ui.app.open_export(&ui.ctx, ExportTarget::Aliases),
        }
        ui.frame(Vec::new());
        let Some(Dialog::Export(form)) = &ui.app.dialog else {
            panic!("Expected export preview");
        };
        if format == Format::Group {
            assert_eq!(form.name(&ui.app.model), "預設");
        }
        let original = ui.current().clone();
        // The calibration arrives after the preview opens, before the export starts.
        let sample = crate::test_support::sample(820);
        let record = sample.record.clone();
        tx.send(Ok(sample)).unwrap();
        ui.app.poll_runtime(&ui.ctx);
        start_export(&mut ui, format);
        ui.frame(Vec::new());
        ui.click(ui.point("×"));
        assert!(matches!(ui.app.dialog, Some(Dialog::Export(_))));
        assert_eq!(ui.app.runtime.app.current.as_deref(), Some(&original));
        assert!(ui.app.runtime.close_blocked());

        finish_export(&mut ui);
        let path = directory
            .read_dir()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let name = path.file_name().unwrap().to_str().unwrap();
        match format {
            Format::Group => assert!(name.starts_with("Default-") && name.ends_with(".bnauth")),
            Format::Full => assert!(name.starts_with("BNAuth-") && name.ends_with(".bnauth")),
            Format::WinAuth2Xml => assert_eq!(name, "已保存的匯出標題.xml"),
            Format::AliasJson => assert_eq!(name, "alias.json"),
        }
        let installed = std::fs::canonicalize(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(ui.app.dialog.is_none());
        let notice = format!(
            "已匯出{}：{}",
            format.label(),
            file_export::display_file_path(&installed)
        );
        assert_eq!(
            ui.app.notifications.visible(Instant::now()),
            [notice.as_str()]
        );
        match format {
            Format::WinAuth2Xml => {
                let xml = String::from_utf8(bytes).unwrap();
                assert!(xml.contains("<servertimediff>820</servertimediff>"));
                assert!(xml.contains(&original.authenticators[0].name));
            }
            Format::Group | Format::Full => {
                let snapshot = if format == Format::Group {
                    bnauth_adapters::native::decode_group(&bytes)
                } else {
                    bnauth_adapters::native::decode(&bytes)
                }
                .unwrap();
                assert_eq!(snapshot.service_time_sync.battlenet.as_ref(), Some(&record));
                assert_eq!(snapshot.authenticators, original.authenticators);
            }
            Format::AliasJson => {
                let json = std::str::from_utf8(&bytes).unwrap();
                let (clock, entries) = json.split_once(r#""authenticators""#).unwrap();
                assert!(clock.contains(r#""service_time_sync""#));
                assert!(clock.contains(&record.server_time_ms.to_string()));
                assert!(!json.contains(r#""description""#));
                assert!(!json.contains(&original.authenticators[0].description));
                assert!(entries.contains(&original.authenticators[0].alias));
            }
        }
        // The earlier manual sync is the only reason for a vault commit.
        wait_runtime(&mut ui);
        let current = ui.current();
        assert_eq!(current.revision, original.revision + 1);
        assert_eq!(current.authenticators, original.authenticators);
        assert_eq!(current.service_time_sync.battlenet.as_ref(), Some(&record));
        assert_eq!(ui.app.runtime.sync_requests, 1);
        assert!(!ui.app.runtime.close_blocked());
    }
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn export_location_display_preserves_local_paths_that_require_verbatim_syntax() {
    use crate::app::file_export::display_file_path;
    for (actual, displayed) in [
        (r"\\?\D:\繁體目錄\匯出.xml", r"D:\繁體目錄\匯出.xml"),
        (
            r"\\?\Volume{12345678-1234-1234-1234-123456789012}\匯出.xml",
            r"\\?\Volume{12345678-1234-1234-1234-123456789012}\匯出.xml",
        ),
        (r"\\?\D:\保留尾點.\匯出.xml", r"\\?\D:\保留尾點.\匯出.xml"),
        (r"\\?\D:\保留空白 \匯出.xml", r"\\?\D:\保留空白 \匯出.xml"),
        (r"\\?\D:\NUL\匯出.xml", r"\\?\D:\NUL\匯出.xml"),
        (r"\\?\D:\繁體目錄\NUL.xml", r"\\?\D:\繁體目錄\NUL.xml"),
    ] {
        assert_eq!(display_file_path(std::path::Path::new(actual)), displayed);
    }
    let long = format!(r"\\?\D:\{}\匯出.xml", "長".repeat(260));
    assert_eq!(display_file_path(std::path::Path::new(&long)), long);
}
