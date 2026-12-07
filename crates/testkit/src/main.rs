mod apple;
mod appledouble_survey;
mod bench;
mod clone_metadata;
mod compare_device;
mod compare_times;
mod compare_tree;
mod concurrent_flush;
mod device_rw;
mod dot_clean;
mod dotclean_mismatch;
mod dump_record;
mod frag_probe;
mod fs_smoke;
mod fuzz_read;
mod inject_fault;
mod layout;
mod levels;
mod make_fragmented;
mod make_hibernated;
mod new_findings;
mod paths;
mod probe_streams;
mod prove_ownership;
mod readahead_race;
mod reencode_index;
mod scenario;
mod seek_bench;
mod sidecar_report;
mod stream_survey;
mod survey_security;
mod warm_budget;
mod watchdog;

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage:
  mntr-testkit compare-tree <image> <source-dir>
  mntr-testkit compare-device <device> <mount-point> <random-sample>
  mntr-testkit clone-metadata <device> <new-image>
  mntr-testkit new-findings <device> <baseline-image>
  mntr-testkit dump-record <image> <record>
  mntr-testkit reencode-index <image>
  mntr-testkit survey-security <image>
  mntr-testkit scenario <fixture> <create-basic|create-many|remove-many|churn> [count]
  mntr-testkit bench <fixture> <chunk-kb>
  mntr-testkit fuzz-read <fixture> <seed> <rounds | round N>
  mntr-testkit inject-fault <image> <bitmap|torn-record|cross-link|index-key|stale-size|security-id|next-instance|link-count>";

fn main() -> ExitCode {
    watchdog::guard_memory();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["compare-tree", image, source] => compare_tree::run(PathBuf::from(image), PathBuf::from(source)),
        ["compare-device", device, mount, sample] => compare_device::run(PathBuf::from(device), PathBuf::from(mount), sample.parse().unwrap_or(300)),
        ["clone-metadata", device, image] => clone_metadata::run(PathBuf::from(device), PathBuf::from(image)),
        ["dump-record", image, record] => dump_record::run(PathBuf::from(image), record),
        ["reencode-index", image] => reencode_index::run(PathBuf::from(image)),
        ["survey-security", image] => survey_security::run(PathBuf::from(image)),
        ["scenario", fixture, workload] => scenario::run(PathBuf::from(fixture), workload, None),
        ["scenario", fixture, workload, count] => scenario::run(PathBuf::from(fixture), workload, Some(count)),
        ["bench", fixture, chunk] => bench::run(PathBuf::from(fixture), chunk.parse().unwrap_or(1024)),
        ["frag-probe", fixture, mebibytes] => frag_probe::run(PathBuf::from(fixture), mebibytes.parse().unwrap_or(64), None),
        ["frag-probe", fixture, mebibytes, step] => frag_probe::run(PathBuf::from(fixture), mebibytes.parse().unwrap_or(64), step.parse().ok()),
        ["make-hibernated", source, target] => make_hibernated::run(PathBuf::from(source), PathBuf::from(target)),
        ["make-fragmented", source, target, files] => make_fragmented::run(PathBuf::from(source), PathBuf::from(target), files.parse().unwrap_or(4000)),
        ["prove-ownership", fixture] => prove_ownership::run(PathBuf::from(fixture)),
        ["fs-smoke", fixture] => fs_smoke::run(PathBuf::from(fixture)),
        ["dot-clean", fixture] => dot_clean::run(PathBuf::from(fixture)),
        ["appledouble-survey", root] => appledouble_survey::run(PathBuf::from(root)),
        ["compare-times", image, root, folder] => compare_times::run(PathBuf::from(image), PathBuf::from(root), PathBuf::from(folder)),
        ["sidecar-report", device, root, folder] => sidecar_report::run(PathBuf::from(device), PathBuf::from(root), PathBuf::from(folder)),
        ["layout", image, root, folder] => layout::run(PathBuf::from(image), PathBuf::from(root), PathBuf::from(folder)),
        ["seek-bench", device, image, count] => seek_bench::run(PathBuf::from(device), PathBuf::from(image), count.parse().unwrap_or(150)),
        ["stream-survey", device, root, folder] => stream_survey::run(PathBuf::from(device), PathBuf::from(root), PathBuf::from(folder)),
        ["dotclean-mismatch", "reproduce", image, records @ ..] => dotclean_mismatch::reproduce(PathBuf::from(image), &records.iter().filter_map(|r| r.parse().ok()).collect::<Vec<u64>>()),
        ["dotclean-mismatch", device] => dotclean_mismatch::run(PathBuf::from(device)),
        ["concurrent-flush", fixture, seconds] => concurrent_flush::run(PathBuf::from(fixture), seconds.parse().unwrap_or(30)),
        ["readahead-race", fixture] => readahead_race::run(PathBuf::from(fixture)),
        ["levels", fixture, files] => levels::run(PathBuf::from(fixture), files.parse().unwrap_or(100)),
        ["warm-budget", fixture] => warm_budget::run(PathBuf::from(fixture)),
        ["new-findings", device, baseline] => new_findings::run(PathBuf::from(device), PathBuf::from(baseline)),
        ["dot-clean", fixture, "plant", target] => dot_clean::plant(PathBuf::from(fixture), PathBuf::from(target)),
        ["device-rw", device, step] => device_rw::run(PathBuf::from(device), step, None),
        ["device-rw", device, step, extra] => device_rw::run(PathBuf::from(device), step, Some(PathBuf::from(extra))),
        ["probe-finder-info", fixture] => probe_streams::probe_finder_info(PathBuf::from(fixture)),
        ["probe-streams", image] => probe_streams::run(PathBuf::from(image)),
        ["inject-fault", image, fault] => inject_fault::run(PathBuf::from(image), fault),
        ["fuzz-read", fixture, seed, rounds] => fuzz_read::run(PathBuf::from(fixture), seed.parse().unwrap_or(1), rounds.parse().unwrap_or(1000), None),
        ["fuzz-read", fixture, seed, "round", only] => fuzz_read::run(PathBuf::from(fixture), seed.parse().unwrap_or(1), 0, only.parse().ok()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match outcome {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
