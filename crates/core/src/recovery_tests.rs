use super::*;
use crate::tests::add_group;

const SERIAL: &str = "us-1234-5678-9012";
const CODE: &str = "aBcD2E3f4g";

fn new_target(vault: &VaultSnapshot) -> RecoveryTarget<'static> {
    RecoveryTarget {
        name: "測試驗證器",
        description: "owner@example.test",
        alias: "美服-A",
        group: vault.ungrouped_id().unwrap(),
    }
}

#[test]
fn recovery_rejects_existing_keys_and_aliases_before_confirming_new_membership() {
    let mut vault = VaultSnapshot::new_empty();
    let group = add_group(&mut vault, "另一分組");
    let seed = Secret::from_bytes([4; 20]);
    let other_material = RecoveryMaterial::new(SERIAL, "OtherGroup").unwrap();
    let first = prepare_recovery(&vault, new_target(&vault), &other_material, &seed)
        .unwrap()
        .candidate(&vault)
        .unwrap();
    let material = RecoveryMaterial::new(SERIAL, CODE).unwrap();
    let target = RecoveryTarget {
        name: "另一分組的驗證器",
        description: "",
        alias: "美服-a",
        group,
    };
    assert!(prepare_recovery(&first, target, &material, &seed).is_err());
    let different = Secret::from_bytes([5; 20]);
    assert!(prepare_recovery(&first, new_target(&first), &material, &different).is_err());
    let added = prepare_recovery(&first, target, &material, &different)
        .unwrap()
        .candidate(&first)
        .unwrap();
    added.validate().unwrap();
    assert_eq!(added.authenticators[0], first.authenticators[0]);
    let record = &added.authenticators[1];
    assert_eq!(record.alias, target.alias);
    assert_eq!(record.secret, different);
    assert_eq!(record.restore_code.as_deref(), Some(CODE));
    assert_eq!(added.group_memberships[1].group_id, group);
    assert_eq!(added.group_memberships[1].authenticator_id, record.id);
    assert_eq!(added.group_memberships[1].sort_order, 0);
}
