"""Fast local checks by default. CI runs the full discovery suite."""

import os
from pathlib import Path

# Select existing cases by name so a rename fails loudly. Keep browser runs,
# whole-gallery comparisons and optional benchmark assets in full discovery.
QUICK = (
    "package_layout.PackageLayoutTests",
    "cli.CommandLineTests.test_public_commands",
    "compiler.StructureTests.test_signatures",
    "compiler.StructureTests.test_mixed_gradient_and_spread",
    "insertions.InsertionTests",
    "local_edits.LocalEditTests",
    "compiler.StructureTests.test_namespace_scope",
    "compiler.StructureTests.test_rejections",
    "compiler.StepTests",
    "compile_time.LanguageTests.test_results_and_formatting",
    "compile_time.RandomTests.test_source_seed_and_macro_replay",
    "execution.ExpansionTests.test_recursive_branches_and_callback",
    "execution.ExpansionTests.test_macro_spread_and_format",
    "observation.ObservationTests.test_nested_scopes",
    "modules.ModuleTests.test_names_aliases_closures_and_format",
    "modules.ModuleTests.test_link_errors_precede_execution",
    "modules.ModuleCLITests.test_cli_build_check_steps_and_source_hash",
    "numeric_engine.NumericEngineTests.test_counted_loop_with_indexed_coefficients",
    "numeric_engine.NumericEngineTests.test_recurrence_preserves_assignment_order_and_final_state",
    "motion.MotionTests",
    "motion.SvgCheckTests",
    "svg_reuse.ReuseTests.test_nested_group_id_collision_and_source_map",
    "space.SpaceTests.test_implicit_camera_and_lens",
    "space.SurfaceTests.test_cube_wire_hidden_and_solid",
    "space.OrbitTests",
    "std3d_primitives.PrimitiveTests.test_shapes_are_independent_js_values_and_drawable",
    "audio.AudioTests.test_delayed_sine_and_manifest",
    "audio.AudioTests.test_clip_uses_only_selected_tracks",
    "std_audio.StandardAudioTests.test_recursive_direct_reads_preserve_outer_inputs",
    "std_audio.StandardAudioTests.test_direct_calls_and_stateful_restart",
    "modules.ModuleTests.test_mdct_decode_once",
    "media.IntegrationTests.test_geometry_and_sound_share_the_declared_duration",
    "incremental.BuildTests.test_directory_layout_and_release",
    "incremental.IncrementalTests.test_conditional_reads_equal_outputs_and_undo",
    "incremental_std_audio.AudioBuildTests.test_schedule_and_graph_inputs",
    "verification.VerificationTests.test_cli_manifest_and_parameter_errors",
    "workflow.ConversionTests.test_xml_roundtrip",
    "workflow.ConversionTests.test_example_index_and_gallery",
)


def load_tests(loader, tests, pattern):
    """Respect explicit file/name filters, including tests outside QUICK."""
    mode = os.environ.get("VELA_TEST_SUITE", "quick")
    if mode not in ("quick", "full"):
        raise ValueError("VELA_TEST_SUITE must be quick or full")
    if mode == "full" or loader.testNamePatterns or pattern not in (None, "test*.py"):
        here = Path(__file__).resolve().parent
        return loader.discover(str(here), pattern or "test*.py", str(here.parent))
    return loader.loadTestsFromNames(f"{__name__}.test_{name}" for name in QUICK)
