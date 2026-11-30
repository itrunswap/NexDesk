"""Instrument only an isolated benchmark checkout of the 0.1.13 release."""
from pathlib import Path
import shutil

root = Path(__file__).resolve().parents[2]
here = Path(__file__).resolve().parent
def insert(path, needle, replacement):
    text = path.read_text(encoding="utf8")
    assert text.count(needle) == 1, (path, needle)
    path.write_text(text.replace(needle, replacement), encoding="utf8")

desktop = root / "apps/desktop/lib"
shutil.copy2(here/"drive.dart", desktop/"bench_drive.dart")
insert(desktop/"main.dart", "import 'ui/nexdesk_theme.dart';",
       "import 'ui/nexdesk_theme.dart';\nimport 'bench_drive.dart';")
insert(desktop/"main.dart", "  if (arguments.length == 2 &&",
       "  driveProfile(desktop, arguments);\n  if (arguments.length == 2 &&")
capture=root/"crates/nexdesk-media/src/capture.rs"
insert(capture,"                    let mut sequence = 0;",
       """                    if let Some(file) = std::env::var_os("NEXDESK_SYNTHETIC_SCROLL") {
                        return run_chart(file.into(), source, &stop_on_worker, &settings, &shared);
                    }
                    let mut sequence = 0;""")
with capture.open("a", encoding="utf8") as f: f.write("\n"+(here/"chart.rs").read_text(encoding="utf8"))
