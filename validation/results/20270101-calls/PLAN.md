# Fresh projects for the call comparison, chosen before any was read

Written on 2027-01-01, before one of these projects was cloned, indexed or scored. Codaris at commit `9387eae` is what gets measured; nothing
in how it binds calls changes between this list and the scores. All projects below are scored once and all scores are published, also where a
rival is ahead. A project falls out only when its referee cannot run at all, and is then named with the reason.

Chosen by name alone: well-known, of a size that a referee can take, and never used in this repository before for tuning or for scores of calls.
Revision: the head of the default branch on the day of cloning.

| Language | Projects |
|---|---|
| C# | FluentValidation/FluentValidation, NLog/NLog, Humanizr/Humanizer |
| Java | jhy/jsoup, junit-team/junit4, square/javapoet |
| Kotlin | square/kotlinpoet, Kotlin/kotlinx-datetime, arrow-kt/arrow |
| C++ | google/leveldb, Tencent/rapidjson, jbeder/yaml-cpp |
| C | libuv/libuv, madler/zlib, DaveGamble/cJSON |
| Go | stretchr/testify, gorilla/websocket, sirupsen/logrus |
| Rust | BurntSushi/rust-csv, crossbeam-rs/crossbeam, dtolnay/anyhow |
| PHP | thephpleague/flysystem, ramsey/uuid, doctrine/inflector |
| Ruby | ruby/reline, ruby/racc, ruby/prime |
| TypeScript, JavaScript, Python | `holdout3` of [`relations_corpus.json`](../../golden/relations_corpus.json), chosen earlier the same way |

Rivals: Repowise 0.66.0 and codegraph 1.6.7 with their default settings. Rules: [referees/README.md](../../harness/referees/README.md#codaris-beside-other-tools).
