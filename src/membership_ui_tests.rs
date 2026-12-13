use super::*;

fn two_selected(search: bool) -> GroupUi {
    two_selected_with_alias(search, "Shared-A")
}

fn two_selected_with_alias(search: bool, alias: &str) -> GroupUi {
    let mut ui = ready_ui_with_named_authenticator("First");
    let mut vault = ui.current().clone();
    vault.authenticators[0].alias = alias.into();
    let common = crate::test_support::add_group(&mut vault, "常用");
    vault.group_memberships.push(bnauth_core::GroupMembership {
        group_id: common,
        authenticator_id: vault.authenticators[0].id,
        sort_order: 0,
    });
    crate::test_support::add_entry(&mut vault, 0, "Shared-B", "", &"22".repeat(20));
    vault.validate().unwrap();
    ui.use_memory_vault(vault);
    if search {
        ui.app.query = if alias.is_empty() { "r" } else { "shARED" }.into();
    }
    ui.app.select_all_visible();
    assert_eq!(ui.app.selected.len(), 2);
    advance_visible(&mut ui, 3);
    ui
}

fn open_first_row(ui: &mut GroupUi) {
    let more = Pos2::new(NORMAL_SIZE.x - 36., ui.point("First").y + 29.);
    click_visible(ui, more);
}

#[test]
fn edit_prunes_only_rows_leaving_the_visible_selection_after_save() {
    for use_key in [false, true] {
        for retry in [false, true] {
            let mut ui = two_selected_with_alias(true, "");
            let ids = ui.app.visible_ids();
            let original = ui.app.runtime.app.current.clone();
            let gate = gated_repository(&mut ui, 1);
            gate.release();
            open_first_row(&mut ui);
            for label in [
                "移動",
                "移動至分組",
                "複製到分組",
                "查看資料",
                "匯出 WinAuth2 XML",
            ] {
                assert!(ui.points(label).is_empty(), "{label}");
            }
            assert!(!ui.points("刪除驗證器").is_empty());
            click_label(&mut ui, "編輯");
            let Some(Dialog::Edit {
                fields: EntryFields { name, .. },
                ..
            }) = &mut ui.app.dialog
            else {
                panic!("edit dialog")
            };
            *name = "Else".into();
            advance_visible(&mut ui, 3);
            click_label(&mut ui, "套用");
            wait_runtime(&mut ui);
            assert!(ui.app.runtime.app.has_pending());
            assert_eq!(ui.app.visible_ids(), ids);
            assert_eq!(ui.app.selected.len(), 2);
            interactive_frame(&mut ui, vec![]);
            if !retry {
                click_label(&mut ui, "放棄");
                assert!(!ui.app.runtime.app.has_pending());
                assert_eq!(gate.commits(), 1);
                assert_eq!(ui.app.runtime.app.current, original);
                assert_eq!(ui.app.visible_ids(), ids);
                assert_eq!(ui.app.selected.len(), 2);
                continue;
            }
            click_label(&mut ui, "重試");
            wait_runtime(&mut ui);
            assert_eq!(gate.commits(), 2);
            assert_eq!(ui.app.visible_ids(), [ids[1]]);
            assert_eq!(ui.app.selected, BTreeSet::from([ids[1]]));
            assert_eq!(ui.app.model.entries.len(), 2);
            assert_eq!(ui.app.model.group_count(ui.app.model.groups[1].id), 1);
            ui.saved_vault();
            advance_visible(&mut ui, 3);
            assert!(!ui.points("取消全選").is_empty());
            assert!(!ui.points("已選 1").is_empty());
            if use_key {
                let focus = egui::Id::unique(("row_title", ids[1]));
                ui.ctx.memory_mut(|m| m.request_focus(focus));
                interactive_frame(
                    &mut ui,
                    vec![key_event(egui::Key::Delete, true, egui::Modifiers::NONE)],
                );
            } else {
                click_label(&mut ui, "刪除");
            }
            assert!(
                matches!(&ui.app.dialog, Some(Dialog::Delete(rows)) if rows.as_slice() == [ids[1]])
            );
        }
    }
}

#[test]
fn reload_reconciles_selection_with_the_confirmed_database() {
    for search in [true, false] {
        let mut ui = two_selected(search);
        let mut disk = ui.current().clone();
        if search {
            disk.authenticators[0].alias.clear();
        } else {
            ui.app.switch_group(ui.app.model.groups[1].id);
            ui.app.select_all_visible();
            disk.groups.pop();
            disk.group_memberships.swap_remove(1);
        }
        disk.revision += 1;
        // The old list is still on screen until the new read is acknowledged.
        ui.app.runtime = crate::test_support::runtime(disk, IMPORT_TEST_TIME);
        ui.app.reload_with_clock_cancel().unwrap();
        wait_runtime(&mut ui);
        assert_eq!(ui.app.group, ui.app.model.default_group());
        if search {
            let visible = ui.app.visible_ids();
            assert_eq!(visible.len(), 1);
            assert_eq!(ui.app.selected.len(), 1);
            assert!(ui.app.selected.contains(&visible[0]));
        } else {
            assert!(ui.app.selected.is_empty());
            assert_eq!(ui.app.visible_ids().len(), 2);
        }
    }
}
