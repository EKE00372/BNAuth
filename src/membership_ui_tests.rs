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
fn alias_grows_left_from_the_copy_button_in_lists_and_searches() {
    let max_alias = format!("Shared{}", "長".repeat(bnauth_core::MAX_ALIAS_CHARS - 6));
    for search in [false, true] {
        let [short, long, clipped] = ["Shared", "Shared-A", &max_alias].map(|alias| {
            let mut ui = two_selected_with_alias(search, alias);
            let code = ui
                .app
                .otp_cache
                .display(&ui.app.model.entries[0].record, ui.app.runtime.frame_time);
            let text_rect = |label: &str| {
                ui.shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(t) if t.galley.text() == label => Some(
                            t.galley
                                .rect
                                .translate(t.pos.to_vec2())
                                .intersect(shape.clip_rect),
                        ),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing text: {label}"))
            };
            let digits = text_rect(&code.formatted);
            let alias = text_rect(alias);
            let copy = ui
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(r)
                        if r.rect.size() == Vec2::splat(32.0)
                            && (r.rect.center().y - digits.center().y).abs() < 1.0 =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .expect("first action button in the code row");
            assert!((alias.center().y - digits.center().y).abs() < 1.0);
            assert!((copy.left() - alias.right() - 8.0).abs() < 1.0);
            assert!(digits.right() < alias.left());
            if search {
                let groups = text_rect("預設／常用");
                assert!(digits.right() < groups.left() && groups.right() < alias.left());
            }
            alias
        });
        assert!((short.right() - long.right()).abs() < 1.0);
        assert!((long.right() - clipped.right()).abs() < 1.0);
        assert!(short.left() > long.left());
        assert!(clipped.width() >= long.width());
    }
}

#[test]
fn remove_or_edit_prunes_only_rows_leaving_the_visible_selection_after_save() {
    for search in [false, true] {
        for retry in [false, true] {
            let mut ui = two_selected_with_alias(search, "");
            let ids = ui.app.visible_ids();
            let original = ui.app.runtime.app.current.clone();
            let gate = gated_repository(&mut ui, 1);
            gate.release();
            open_first_row(&mut ui);
            if search {
                for label in [
                    "移動",
                    "移動至分組",
                    "複製到分組",
                    "從分組移除",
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
            } else {
                click_label(&mut ui, "從分組移除");
            }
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
            if search {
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
fn restricted_vault_allows_removal_but_blocks_edit_copy_and_move() {
    let mut ui = two_selected(false);
    let target = ui.submit_group("空白目標");
    wait_runtime(&mut ui);
    let outside = Pos2::new(20.0, NORMAL_SIZE.y / 2.0);
    for limited in [false, true] {
        ui.app.runtime.app.repository_state.growth_limited = limited;
        advance_visible(&mut ui, 2);
        assert!(ui.points(READ_ONLY_UPDATE_NOTICE).is_empty());
        assert_eq!(ui.app.selected.len(), 2);
        click_label(&mut ui, "移動");
        assert_eq!(egui::Popup::is_any_open(&ui.ctx), !limited);
        assert_eq!(ui.points("空白目標    0").is_empty(), limited);
        if !limited {
            click_visible(&mut ui, outside);
        }
        for action in ["移動至分組", "複製到分組"] {
            open_first_row(&mut ui);
            hover_submenu(&mut ui, action);
            assert_eq!(ui.points("空白目標    0").is_empty(), limited, "{action}");
            assert!(ui.points("常用    1").is_empty(), "{action}");
            click_visible(&mut ui, outside);
        }
    }
    open_first_row(&mut ui);
    click_label(&mut ui, "編輯");
    assert!(ui.app.dialog.is_none());
    if !egui::Popup::is_any_open(&ui.ctx) {
        open_first_row(&mut ui);
    }
    click_label(&mut ui, "從分組移除");
    wait_runtime(&mut ui);
    assert_eq!(ui.app.model.group_count(ui.app.model.default_group()), 1);
    assert_eq!(ui.app.model.group_count(ui.app.model.groups[1].id), 1);
    assert_eq!(ui.app.model.group_count(target), 0);
    assert_eq!(ui.app.model.entries.len(), 2);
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
