use vela_core::{
    scene::{Stats, Time},
    Execution, Output,
};
fn main() {
    let mut vm = Execution::new(Default::default());
    let plan = vm
        .compile(
            Output::scene(Time(0, 1)),
            r#"vela! 0.9; duration! 3s; svg! "0 0 32 16" {rect! $(4*time) 0 4 8 fill=red;}"#,
        )
        .unwrap();
    let frame = |t| {
        plan.frame(Time(t, 1), None, None, &mut Stats::default())
            .unwrap()
            .1
            .pixels
    };
    let expected = [frame(0), frame(1), frame(2)];
    assert_ne!(expected[0], expected[2]);
    for _ in 0..5 {
        let start = std::time::Instant::now();
        for i in 0..2000 {
            let j = [2, 0, 1, 2][i % 4];
            assert_eq!(frame(j as _), expected[j]);
        }
        println!("{}", start.elapsed().as_nanos());
    }
}
