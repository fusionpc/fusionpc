//! A test sandbox leaves FusionPC without the machine-wide backup folder, whatever this PC has in
//! it. In a process of its own (an integration test), so the switch cannot reach other tests.

#[test]
fn a_sandbox_has_no_machine_wide_backup_folder() {
    fusionpc_core::regclean::hide_machine_data();
    assert_eq!(fusionpc_core::regclean::machine_backup_dir(), None);
}
