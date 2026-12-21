//! Route external MATSim link IDs or measure ordered full-path query throughput.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use multimodal_matsim_router::car::{Request, TimeBins, Workspace, matsim::Network};
use serde::Deserialize;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
#[derive(Parser)]
struct Cli {
    #[arg(long)]
    config: PathBuf,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Route {
        from: String,
        to: String,
        departure: String,
    },
    Benchmark {
        #[arg(long, default_value_t = 10000)]
        queries: usize,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    network: PathBuf,
    #[serde(default)]
    travel_time: TimeBins,
    #[serde(default)]
    weight: Vec<Weight>,
    threads: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Weight {
    bin: u32,
    link: String,
    seconds: f32,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg: Config = toml::from_str(&std::fs::read_to_string(&cli.config)?)?;
    let threads = cfg.threads.unwrap_or(1);
    ensure!((1..=1024).contains(&threads), "invalid threads");
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    cfg.travel_time.validate()?;
    let started = Instant::now();
    let net = Network::read(
        &cli.config
            .parent()
            .context("missing directory")?
            .join(cfg.network),
    )?;
    let loaded = started.elapsed();
    let started = Instant::now();
    let restrictions = net.prohibited.len();
    let (mut router, net) = net.into_router(cfg.travel_time)?;
    let built = started.elapsed();
    for w in cfg.weight {
        router.set_weight(w.bin, net.id(&w.link)?, w.seconds)?;
    }
    match cli.command {
        Command::Route {
            from,
            to,
            departure,
        } => {
            let bin = cfg
                .travel_time
                .bin(multimodal_matsim_router::car::departure(&departure)?);
            let route = router.prepare(bin)?.route(
                net.id(&from)?,
                net.id(&to)?,
                &mut Workspace::default(),
            )?;
            let value=route.map(|r|serde_json::json!({"bin":bin,"travel_s":r.travel_time().as_secs_f64(),"links":r.links.iter().map(|&i|&net.names[i as usize]).collect::<Vec<_>>()}));
            println!("{}", serde_json::to_string(&value)?);
        }
        Command::Benchmark { queries } => {
            ensure!(queries > 0, "positive query count required");
            let started = Instant::now();
            router.prepare(0)?;
            let customized = started.elapsed();
            let (states, edges) = router.size();
            println!(
                "links={} restrictions={} states={states} arcs={edges} load={loaded:?} topology={built:?} customize={customized:?}",
                net.names.len(),
                restrictions
            );
            let mut rng = 1u64;
            let mut draw = || {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                (rng >> 32) as u32 % net.names.len() as u32
            };
            let requests: Vec<_> = (0..queries)
                .map(|_| Request {
                    from: draw(),
                    to: draw(),
                    departure: Duration::ZERO,
                })
                .collect();
            pool.install(|| router.batch(&requests[..queries.min(1000)]))?;
            let started = Instant::now();
            let results = pool.install(|| router.batch(&requests))?;
            let elapsed = started.elapsed();
            println!(
                "workers={threads} queries={queries} reachable={} links_returned={} elapsed={elapsed:?} queries_s={:.0}",
                results.iter().flatten().count(),
                results
                    .iter()
                    .flatten()
                    .map(|p| p.links.len())
                    .sum::<usize>(),
                queries as f64 / elapsed.as_secs_f64()
            );
        }
    }
    Ok(())
}
