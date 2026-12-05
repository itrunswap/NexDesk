#[path = "../tests/support/mod.rs"]
mod support;

use std::time::Duration;

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        for (index, model) in support::CASES.into_iter().enumerate() {
            for repeat in 0..3 {
                let seed = 123 + index as u64 * 13 + repeat;
                let result =
                    tokio::time::timeout(Duration::from_secs(12), support::run(model, seed, 120))
                        .await
                        .unwrap();
                println!("seed={seed} {}", result.line());
            }
        }
        let ramp = support::Model {
            label: "UDP queue ramp",
            ramp: true,
            ..support::CASES[0]
        };
        let result = tokio::time::timeout(Duration::from_secs(12), support::run(ramp, 18, 170))
            .await
            .unwrap();
        println!("seed=18 {}", result.line());
    });
}
