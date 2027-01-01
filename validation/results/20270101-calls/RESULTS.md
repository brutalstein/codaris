# Calls in projects nobody had looked at

Who calls what, in projects that were chosen by name and written down before they were cloned: [the first set](PLAN.md),
[the second](PLAN2.md) and [the third](PLAN3.md). The numbers are F1 in percent of the links from a function to the definition it calls, the mean over the projects
of a language. Right is only the exact definition that the compiler, or for Ruby the running program, means. Every score of a first look is
here, also where a rival is ahead. The rules are in [referees/README.md](../../harness/referees/README.md#codaris-beside-other-tools).

These are first looks. What went wrong in them was used afterwards to make Codaris better, so later scores on the same projects are higher
and prove less. They are not in these tables.

## Third set: Codaris at `d8370e1`, 36 projects

Ahead in 9 of 12 languages. Measured after everything below had been learned from the first two sets, so this is the best guess at what a
project nobody has looked at gives. A second scorer, written apart from the first and with names found by ctags, says the same of who is ahead
in all twelve ([`rescore.py`](../../harness/referees/rescore.py)).

| Language | Projects | Codaris | codegraph | Repowise | Ahead |
|---|---:|---:|---:|---:|---|
| C | 3 | 93.0 | 98.4 | 97.7 | codegraph |
| C# | 3 | 97.7 | 63.5 | 93.1 | Codaris |
| C++ | 3 | 95.6 | 85.3 | 82.5 | Codaris |
| Go | 3 | 100.0 | 99.3 | 87.1 | Codaris |
| Java | 3 | 98.9 | 90.9 | 99.9 | Repowise |
| JavaScript | 3 | 95.4 | 75.9 | 64.1 | Codaris |
| Kotlin | 3 | 90.4 | 80.7 | 86.5 | Codaris |
| PHP | 3 | 99.5 | 84.3 | 98.7 | Codaris |
| Python | 3 | 99.5 | 91.9 | 98.2 | Codaris |
| Ruby | 3 | 80.3 | 71.7 | 42.0 | Codaris |
| Rust | 3 | 93.5 | 86.8 | 94.6 | Repowise |
| TypeScript | 3 | 96.7 | 89.6 | 68.8 | Codaris |

<details><summary>Every project: recall / precision = F1</summary>

| Language | Project | Codaris | codegraph | Repowise |
|---|---|---:|---:|---:|
| C | akheron/jansson | 99.8 / 99.8 = 99.8 | 100.0 / 100.0 = 100.0 | 99.6 / 99.3 = 99.4 |
| C | json-c/json-c | 65.7 / 99.6 = 79.2 | 95.4 / 99.7 = 97.5 | 92.7 / 96.4 = 94.5 |
| C | redis/hiredis | 100.0 / 99.9 = 99.9 | 99.7 / 95.7 = 97.7 | 100.0 / 98.2 = 99.1 |
| C# | JoshClose/CsvHelper | 97.5 / 96.1 = 96.8 | 71.8 / 87.0 = 78.7 | 91.9 / 98.2 = 95.0 |
| C# | Tyrrrz/CliWrap | 97.0 / 98.8 = 97.9 | 45.6 / 63.2 = 53.0 | 75.9 / 98.0 = 85.6 |
| C# | jbogard/MediatR | 97.1 / 99.8 = 98.4 | 80.0 / 46.7 = 59.0 | 97.3 / 100.0 = 98.7 |
| C++ | jarro2783/cxxopts | 94.8 / 95.4 = 95.1 | 77.9 / 91.3 = 84.0 | 93.6 / 97.3 = 95.4 |
| C++ | leethomason/tinyxml2 | 98.7 / 99.5 = 99.1 | 84.0 / 89.3 = 86.6 | 98.0 / 99.3 = 98.7 |
| C++ | p-ranav/argparse | 89.9 / 95.2 = 92.5 | 83.0 / 87.6 = 85.2 | 40.1 / 80.6 = 53.5 |
| Go | julienschmidt/httprouter | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 | 96.0 / 100.0 = 98.0 |
| Go | labstack/echo | 100.0 / 100.0 = 100.0 | 99.1 / 98.1 = 98.6 | 76.6 / 100.0 = 86.7 |
| Go | pelletier/go-toml | 100.0 / 100.0 = 100.0 | 99.4 / 99.4 = 99.4 | 62.1 / 100.0 = 76.6 |
| Java | JodaOrg/joda-time | 98.1 / 98.0 = 98.1 | 85.5 / 98.1 = 91.4 | 100.0 / 100.0 = 100.0 |
| Java | apache/commons-io | 99.5 / 98.5 = 99.0 | 85.1 / 93.0 = 88.8 | 99.5 / 99.9 = 99.7 |
| Java | stleary/JSON-java | 99.5 / 99.6 = 99.6 | 90.2 / 94.8 = 92.4 | 100.0 / 100.0 = 100.0 |
| JavaScript | debug-js/debug | 100.0 / 100.0 = 100.0 | 37.5 / 100.0 = 54.5 | 25.0 / 100.0 = 40.0 |
| JavaScript | jaredhanson/passport | 100.0 / 100.0 = 100.0 | 93.3 / 100.0 = 96.5 | 53.3 / 100.0 = 69.6 |
| JavaScript | lukeed/polka | 100.0 / 75.8 = 86.2 | 92.0 / 65.7 = 76.7 | 76.0 / 90.5 = 82.6 |
| Kotlin | Kotlin/kotlinx.collections.immutable | 93.6 / 95.5 = 94.5 | 82.6 / 75.1 = 78.6 | 93.4 / 97.4 = 95.4 |
| Kotlin | cashapp/turbine | 94.2 / 98.7 = 96.4 | 74.6 / 82.5 = 78.3 | 100.0 / 100.0 = 100.0 |
| Kotlin | mockk/mockk | 69.2 / 95.8 = 80.4 | 79.5 / 91.5 = 85.1 | 47.4 / 98.9 = 64.1 |
| PHP | phpseclib/phpseclib | 98.0 / 99.1 = 98.5 | 79.9 / 93.8 = 86.3 | 96.1 / 96.9 = 96.5 |
| PHP | thephpleague/csv | 99.9 / 100.0 = 99.9 | 78.0 / 96.8 = 86.3 | 99.6 / 99.7 = 99.6 |
| PHP | vlucas/phpdotenv | 100.0 / 100.0 = 100.0 | 69.7 / 94.5 = 80.2 | 100.0 / 100.0 = 100.0 |
| Python | encode/httpcore | 99.7 / 98.2 = 99.0 | 79.6 / 93.1 = 85.8 | 93.3 / 98.1 = 95.7 |
| Python | jpadilla/pyjwt | 100.0 / 99.8 = 99.9 | 96.5 / 99.4 = 97.9 | 98.9 / 99.7 = 99.3 |
| Python | pallets/itsdangerous | 99.2 / 100.0 = 99.6 | 87.5 / 97.2 = 92.1 | 99.2 / 100.0 = 99.6 |
| Ruby | ruby/erb | 78.7 / 90.8 = 84.3 | 63.3 / 88.8 = 73.9 | 30.0 / 71.4 = 42.2 |
| Ruby | ruby/irb | 95.5 / 93.2 = 94.3 | 81.8 / 90.9 = 86.1 | 54.1 / 94.6 = 68.9 |
| Ruby | ruby/ostruct | 53.1 / 75.0 = 62.2 | 38.0 / 100.0 = 55.1 | 8.0 / 100.0 = 14.8 |
| Rust | bitflags/bitflags | 84.6 / 100.0 = 91.7 | 85.0 / 98.0 = 91.0 | 90.3 / 99.5 = 94.7 |
| Rust | dtolnay/semver | 92.6 / 92.6 = 92.6 | 92.6 / 91.3 = 91.9 | 91.1 / 93.0 = 92.0 |
| Rust | rust-itertools/itertools | 96.2 / 96.0 = 96.1 | 68.6 / 88.7 = 77.3 | 95.5 / 98.6 = 97.0 |
| TypeScript | honojs/node-server | 98.4 / 97.4 = 97.9 | 89.6 / 100.0 = 94.5 | 61.5 / 100.0 = 76.1 |
| TypeScript | tinylibs/tinybench | 85.3 / 100.0 = 92.1 | 67.5 / 99.5 = 80.4 | 44.4 / 100.0 = 61.5 |
| TypeScript | unjs/unstorage | 100.0 / 100.0 = 100.0 | 91.0 / 96.9 = 93.9 | 52.4 / 100.0 = 68.8 |

</details>

What this set showed was mended afterwards as well, and these projects count as tuning projects from now on. The mends are
[trials 44 to 47](../../../docs/engineering/TRIALS.md): a header that the build makes (json-c 79.2 to 96.5), a comma at the end of type parameters in
Kotlin (MockK 80.4 to 92.8), a module that hid a function of its name and a `#[cfg]` that nobody sets in Rust (bitflags 91.7 to 95.0, semver
92.6 to 99.7). [`improved-on.json`](improved-on.json) has the scores of all 220 projects, with their revisions, after the mends. They show what is
possible now and prove nothing about a project nobody has looked at.

## Second set: Codaris at `054e4e8`, 36 projects

Ahead in 5 of 12 languages. Codaris ran out of stack on `Kotlin/kotlinx.serialization` and ended without an answer, which counts as zero:
a `companion object` that is itself of the class it stands in sent it round in a circle. The bug is fixed since.

| Language | Projects | Codaris | codegraph | Repowise | Ahead |
|---|---:|---:|---:|---:|---|
| C | 3 | 86.2 | 98.0 | 82.5 | codegraph |
| C# | 3 | 96.0 | 68.3 | 96.1 | Repowise |
| C++ | 3 | 80.6 | 86.2 | 83.7 | codegraph |
| Go | 3 | 99.8 | 98.9 | 95.2 | Codaris |
| Java | 3 | 99.2 | 89.1 | 99.6 | Repowise |
| JavaScript | 3 | 97.6 | 82.7 | 86.5 | Codaris |
| Kotlin | 3 | 52.0 | 75.2 | 93.2 | Repowise |
| PHP | 3 | 99.9 | 94.6 | 98.1 | Codaris |
| Python | 3 | 96.0 | 96.8 | 99.2 | Repowise |
| Ruby | 3 | 80.9 | 65.2 | 50.4 | Codaris |
| Rust | 3 | 94.6 | 89.3 | 96.2 | Repowise |
| TypeScript | 3 | 99.7 | 96.6 | 86.6 | Codaris |

<details><summary>Every project: recall / precision = F1</summary>

| Language | Project | Codaris | codegraph | Repowise |
|---|---|---:|---:|---:|
| C | benhoyt/inih | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 |
| C | libevent/libevent | 98.4 / 97.9 = 98.2 | 98.5 / 92.3 = 95.3 | 97.7 / 95.0 = 96.3 |
| C | libexpat/libexpat | 43.4 / 99.6 = 60.5 | 98.9 / 98.3 = 98.6 | 37.6 / 79.9 = 51.2 |
| C# | AutoMapper/AutoMapper | 97.7 / 99.0 = 98.3 | 48.2 / 91.7 = 63.2 | 97.4 / 99.8 = 98.6 |
| C# | commandlineparser/commandline | 89.8 / 92.9 = 91.3 | 58.9 / 93.6 = 72.3 | 89.2 / 98.8 = 93.7 |
| C# | restsharp/RestSharp | 97.9 / 98.6 = 98.3 | 64.4 / 75.0 = 69.3 | 93.5 / 98.5 = 95.9 |
| C++ | CLIUtils/CLI11 | 85.6 / 82.0 = 83.8 | 80.0 / 90.9 = 85.1 | 81.4 / 92.4 = 86.5 |
| C++ | gabime/spdlog | 82.8 / 93.2 = 87.7 | 83.0 / 93.5 = 87.9 | 81.6 / 95.0 = 87.8 |
| C++ | zeux/pugixml | 68.0 / 73.0 = 70.4 | 78.2 / 94.9 = 85.7 | 67.4 / 89.0 = 76.7 |
| Go | etcd-io/bbolt | 100.0 / 100.0 = 100.0 | 98.7 / 99.8 = 99.3 | 83.9 / 98.9 = 90.8 |
| Go | spf13/viper | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 | 99.8 / 100.0 = 99.9 |
| Go | uber-go/zap | 99.0 / 100.0 = 99.5 | 96.2 / 98.5 = 97.3 | 90.3 / 99.7 = 94.8 |
| Java | apache/commons-csv | 99.2 / 99.1 = 99.2 | 74.3 / 97.8 = 84.5 | 99.9 / 99.8 = 99.9 |
| Java | apache/commons-lang | 98.4 / 98.3 = 98.3 | 87.3 / 93.7 = 90.4 | 99.4 / 99.7 = 99.5 |
| Java | square/retrofit | 100.0 / 100.0 = 100.0 | 88.6 / 96.7 = 92.5 | 99.0 / 100.0 = 99.5 |
| JavaScript | mde/ejs | 98.4 / 100.0 = 99.2 | 44.3 / 100.0 = 61.4 | 60.7 / 100.0 = 75.5 |
| JavaScript | mochajs/mocha | 90.8 / 98.6 = 94.5 | 85.3 / 96.6 = 90.6 | 81.2 / 96.0 = 88.0 |
| JavaScript | moment/luxon | 98.3 / 100.0 = 99.2 | 92.6 / 100.0 = 96.2 | 93.2 / 98.7 = 95.8 |
| Kotlin | Kotlin/kotlinx-io | 88.9 / 90.2 = 89.6 | 80.5 / 87.0 = 83.7 | 94.4 / 98.5 = 96.4 |
| Kotlin | Kotlin/kotlinx.serialization | 0.0 / 0.0 = 0.0 | 82.2 / 86.3 = 84.2 | 87.6 / 98.2 = 92.6 |
| Kotlin | ajalt/clikt | 54.2 / 85.7 = 66.4 | 44.8 / 81.7 = 57.9 | 83.7 / 99.0 = 90.7 |
| PHP | symfony/console | 99.8 / 99.9 = 99.8 | 91.0 / 95.9 = 93.4 | 97.3 / 96.9 = 97.1 |
| PHP | symfony/yaml | 100.0 / 100.0 = 100.0 | 98.5 / 100.0 = 99.2 | 100.0 / 100.0 = 100.0 |
| PHP | thephpleague/commonmark | 99.9 / 99.9 = 99.9 | 87.3 / 95.5 = 91.2 | 97.2 / 97.0 = 97.1 |
| Python | gruns/furl | 80.0 / 99.6 = 88.7 | 86.8 / 100.0 = 92.9 | 97.0 / 99.4 = 98.1 |
| Python | jaraco/keyring | 99.0 / 99.5 = 99.3 | 96.6 / 98.0 = 97.3 | 99.5 / 99.5 = 99.5 |
| Python | python-humanize/humanize | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 |
| Ruby | ruby/logger | 90.6 / 88.5 = 89.6 | 57.8 / 93.2 = 71.3 | 39.0 / 80.6 = 52.5 |
| Ruby | ruby/net-imap | 64.7 / 86.3 = 74.0 | 44.6 / 92.2 = 60.1 | 29.7 / 72.6 = 42.2 |
| Ruby | ruby/uri | 67.2 / 96.1 = 79.1 | 47.9 / 97.9 = 64.3 | 40.0 / 96.7 = 56.6 |
| Rust | hyperium/http | 96.3 / 93.6 = 95.0 | 90.1 / 95.7 = 92.8 | 96.1 / 99.6 = 97.8 |
| Rust | rust-lang/log | 90.9 / 94.2 = 92.5 | 70.6 / 88.6 = 78.6 | 88.2 / 95.7 = 91.8 |
| Rust | servo/rust-url | 95.4 / 97.5 = 96.4 | 94.8 / 98.4 = 96.5 | 98.3 / 99.4 = 98.9 |
| TypeScript | panva/jose | 99.2 / 99.9 = 99.5 | 90.7 / 98.8 = 94.6 | 88.2 / 99.0 = 93.3 |
| TypeScript | unjs/ofetch | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 | 73.7 / 92.9 = 82.2 |
| TypeScript | vuejs/pinia | 100.0 / 98.9 = 99.5 | 91.8 / 98.8 = 95.2 | 73.2 / 99.2 = 84.3 |

</details>

## First set: Codaris at `9387eae`, 66 projects

Ahead in 7 of 12 languages.

| Language | Projects | Codaris | codegraph | Repowise | Ahead |
|---|---:|---:|---:|---:|---|
| C | 3 | 76.1 | 83.2 | 72.6 | codegraph |
| C# | 3 | 94.6 | 71.9 | 97.5 | Repowise |
| C++ | 3 | 88.9 | 88.5 | 93.1 | Repowise |
| Go | 3 | 98.5 | 97.7 | 89.8 | Codaris |
| Java | 3 | 99.4 | 86.1 | 99.9 | Repowise |
| JavaScript | 4 | 86.2 | 93.3 | 85.3 | codegraph |
| Kotlin | 3 | 88.1 | 70.5 | 76.4 | Codaris |
| PHP | 3 | 99.2 | 86.6 | 98.5 | Codaris |
| Python | 19 | 99.1 | 92.3 | 93.3 | Codaris |
| Ruby | 3 | 87.4 | 68.5 | 51.7 | Codaris |
| Rust | 3 | 97.3 | 90.2 | 96.6 | Codaris |
| TypeScript | 16 | 99.3 | 84.7 | 71.5 | Codaris |

<details><summary>Every project: recall / precision = F1</summary>

| Language | Project | Codaris | codegraph | Repowise |
|---|---|---:|---:|---:|
| C | DaveGamble/cJSON | 100.0 / 99.7 = 99.9 | 100.0 / 100.0 = 100.0 | 99.6 / 100.0 = 99.8 |
| C | libuv/libuv | 23.2 / 58.5 = 33.3 | 51.7 / 52.3 = 52.0 | 32.6 / 81.3 = 46.5 |
| C | madler/zlib | 96.0 / 94.4 = 95.2 | 96.8 / 98.4 = 97.6 | 67.6 / 75.8 = 71.5 |
| C# | FluentValidation/FluentValidation | 92.7 / 95.9 = 94.3 | 55.1 / 96.0 = 70.0 | 99.0 / 99.8 = 99.4 |
| C# | Humanizr/Humanizer | 96.8 / 91.1 = 93.9 | 71.3 / 88.7 = 79.1 | 93.9 / 99.4 = 96.5 |
| C# | NLog/NLog | 94.8 / 96.6 = 95.7 | 58.8 / 76.5 = 66.5 | 93.7 / 99.4 = 96.5 |
| C++ | Tencent/rapidjson | 72.1 / 93.0 = 81.2 | 70.2 / 95.7 = 81.0 | 73.4 / 98.9 = 84.3 |
| C++ | google/leveldb | 95.4 / 97.5 = 96.4 | 93.5 / 93.9 = 93.7 | 99.5 / 99.6 = 99.5 |
| C++ | jbeder/yaml-cpp | 82.0 / 97.8 = 89.2 | 89.4 / 92.3 = 90.8 | 94.0 / 97.3 = 95.6 |
| Go | gorilla/websocket | 100.0 / 100.0 = 100.0 | 98.3 / 98.3 = 98.3 | 96.8 / 98.9 = 97.8 |
| Go | sirupsen/logrus | 91.4 / 100.0 = 95.5 | 94.6 / 99.0 = 96.7 | 87.4 / 98.5 = 92.7 |
| Go | stretchr/testify | 100.0 / 100.0 = 100.0 | 96.1 / 100.0 = 98.0 | 66.4 / 97.0 = 78.8 |
| Java | jhy/jsoup | 99.8 / 99.7 = 99.8 | 84.4 / 97.5 = 90.5 | 100.0 / 100.0 = 100.0 |
| Java | junit-team/junit4 | 99.3 / 99.6 = 99.4 | 90.1 / 95.1 = 92.5 | 99.9 / 100.0 = 99.9 |
| Java | square/javapoet | 99.2 / 98.8 = 99.0 | 67.5 / 85.0 = 75.3 | 99.6 / 100.0 = 99.8 |
| JavaScript | expressjs/express | 35.6 / 100.0 = 52.5 | 86.7 / 92.9 = 89.7 | 64.4 / 90.6 = 75.3 |
| JavaScript | nodejs/undici | 96.9 / 97.6 = 97.2 | 92.1 / 97.1 = 94.5 | 84.6 / 97.2 = 90.5 |
| JavaScript | npm/node-semver | 90.9 / 100.0 = 95.2 | 80.3 / 100.0 = 89.1 | 81.3 / 100.0 = 89.7 |
| JavaScript | primus/eventemitter3 | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 | 75.0 / 100.0 = 85.7 |
| Kotlin | Kotlin/kotlinx-datetime | 86.5 / 93.4 = 89.8 | 72.3 / 79.4 = 75.7 | 82.1 / 95.5 = 88.3 |
| Kotlin | arrow-kt/arrow | 85.3 / 73.0 = 78.7 | 72.1 / 84.0 = 77.6 | 68.1 / 92.9 = 78.6 |
| Kotlin | square/kotlinpoet | 95.2 / 96.3 = 95.8 | 49.9 / 70.0 = 58.2 | 46.6 / 94.0 = 62.3 |
| PHP | doctrine/inflector | 100.0 / 100.0 = 100.0 | 94.4 / 97.7 = 96.0 | 99.7 / 97.8 = 98.8 |
| PHP | ramsey/uuid | 97.0 / 99.3 = 98.1 | 73.6 / 86.0 = 79.4 | 96.9 / 97.3 = 97.1 |
| PHP | thephpleague/flysystem | 99.4 / 99.4 = 99.4 | 81.2 / 87.8 = 84.4 | 99.5 / 99.6 = 99.6 |
| Python | Delgan/loguru | 99.9 / 100.0 = 99.9 | 99.1 / 90.4 = 94.5 | 99.5 / 89.0 = 94.0 |
| Python | aio-libs/aiohttp | 98.9 / 99.8 = 99.4 | 81.7 / 93.4 = 87.1 | 95.6 / 98.1 = 96.9 |
| Python | bottlepy/bottle | 99.8 / 100.0 = 99.9 | 86.9 / 99.2 = 92.6 | 99.3 / 94.8 = 97.0 |
| Python | coleifer/peewee | 99.4 / 98.4 = 98.9 | 84.5 / 95.5 = 89.7 | 98.6 / 92.2 = 95.3 |
| Python | cookiecutter/cookiecutter | 100.0 / 100.0 = 100.0 | 99.7 / 92.3 = 95.9 | 100.0 / 92.3 = 96.0 |
| Python | dateutil/dateutil | 99.5 / 99.9 = 99.7 | 94.1 / 99.4 = 96.7 | 97.4 / 91.7 = 94.5 |
| Python | davidhalter/parso | 99.0 / 99.7 = 99.4 | 94.2 / 99.7 = 96.9 | 97.8 / 99.9 = 98.8 |
| Python | encode/starlette | 99.9 / 100.0 = 99.9 | 94.8 / 79.1 = 86.2 | 94.1 / 95.6 = 94.8 |
| Python | gorakhargosh/watchdog | 99.7 / 99.9 = 99.8 | 91.7 / 90.5 = 91.1 | 99.7 / 99.5 = 99.6 |
| Python | httpie/cli | 97.6 / 100.0 = 98.8 | 96.6 / 97.7 = 97.1 | 97.9 / 97.8 = 97.8 |
| Python | hynek/structlog | 99.8 / 99.7 = 99.8 | 95.9 / 97.8 = 96.8 | 83.1 / 91.2 = 87.0 |
| Python | msiemens/tinydb | 95.1 / 100.0 = 97.5 | 66.4 / 99.5 = 79.6 | 94.1 / 96.0 = 95.0 |
| Python | networkx/networkx | 97.9 / 98.8 = 98.4 | 93.2 / 99.7 = 96.3 | 55.6 / 94.0 = 69.9 |
| Python | pygments/pygments | 98.8 / 99.8 = 99.3 | 91.8 / 96.2 = 94.0 | 98.7 / 99.4 = 99.1 |
| Python | python-pendulum/pendulum | 93.7 / 94.8 = 94.2 | 80.6 / 99.1 = 88.9 | 64.7 / 91.9 = 76.0 |
| Python | python-poetry/poetry-core | 99.1 / 99.7 = 99.4 | 91.9 / 98.1 = 94.9 | 99.0 / 98.2 = 98.6 |
| Python | pytoolz/toolz | 99.7 / 99.7 = 99.7 | 97.7 / 97.8 = 97.8 | 91.5 / 90.4 = 90.9 |
| Python | scrapy/scrapy | 99.8 / 99.8 = 99.8 | 92.5 / 97.7 = 95.1 | 95.4 / 97.8 = 96.6 |
| Python | tkem/cachetools | 97.6 / 100.0 = 98.8 | 92.2 / 73.7 = 81.9 | 96.0 / 94.7 = 95.3 |
| Ruby | ruby/prime | 68.3 / 97.6 = 80.4 | 43.3 / 59.1 = 50.0 | 16.7 / 38.5 = 23.3 |
| Ruby | ruby/racc | 82.0 / 94.8 = 87.9 | 69.2 / 94.7 = 80.0 | 41.8 / 89.6 = 57.0 |
| Ruby | ruby/reline | 89.6 / 98.8 = 94.0 | 62.3 / 96.2 = 75.6 | 60.7 / 97.6 = 74.9 |
| Rust | BurntSushi/rust-csv | 98.4 / 98.9 = 98.7 | 94.3 / 94.3 = 94.3 | 99.2 / 99.9 = 99.5 |
| Rust | crossbeam-rs/crossbeam | 99.1 / 97.6 = 98.3 | 89.1 / 87.7 = 88.4 | 96.1 / 98.0 = 97.0 |
| Rust | dtolnay/anyhow | 94.1 / 95.7 = 94.9 | 86.4 / 89.8 = 88.1 | 87.8 / 99.6 = 93.3 |
| TypeScript | date-fns/date-fns | 97.9 / 100.0 = 99.0 | 95.2 / 99.2 = 97.1 | 85.4 / 99.7 = 92.0 |
| TypeScript | inversify/InversifyJS | 100.0 / 100.0 = 100.0 | 15.0 / 12.0 = 13.3 | 0.0 / 0.0 = 0.0 |
| TypeScript | isaacs/minimatch | 100.0 / 100.0 = 100.0 | 91.3 / 98.2 = 94.7 | 88.2 / 100.0 = 93.7 |
| TypeScript | isaacs/node-glob | 100.0 / 100.0 = 100.0 | 97.5 / 95.1 = 96.3 | 90.5 / 100.0 = 95.0 |
| TypeScript | kysely-org/kysely | 98.9 / 99.9 = 99.4 | 63.9 / 93.9 = 76.1 | 66.6 / 99.5 = 79.8 |
| TypeScript | microsoft/tsyringe | 99.3 / 100.0 = 99.6 | 77.2 / 98.1 = 86.4 | 72.8 / 100.0 = 84.3 |
| TypeScript | nanostores/nanostores | 96.9 / 100.0 = 98.4 | 81.2 / 96.2 = 88.1 | 62.5 / 95.2 = 75.5 |
| TypeScript | paulmillr/chokidar | 98.5 / 99.7 = 99.1 | 83.2 / 97.2 = 89.7 | 77.8 / 99.8 = 87.4 |
| TypeScript | pmndrs/jotai | 92.9 / 99.8 = 96.2 | 90.1 / 98.9 = 94.3 | 19.6 / 98.3 = 32.7 |
| TypeScript | redis/ioredis | 95.0 / 100.0 = 97.5 | 82.2 / 98.1 = 89.4 | 65.5 / 96.3 = 78.0 |
| TypeScript | sindresorhus/p-queue | 100.0 / 100.0 = 100.0 | 96.1 / 98.8 = 97.5 | 41.3 / 98.7 = 58.3 |
| TypeScript | supermacro/neverthrow | 100.0 / 100.0 = 100.0 | 75.5 / 99.1 = 85.7 | 11.4 / 100.0 = 20.5 |
| TypeScript | trpc/trpc | 98.2 / 100.0 = 99.0 | 77.4 / 97.0 = 86.1 | 66.9 / 99.6 = 80.0 |
| TypeScript | typeorm/typeorm | 99.9 / 100.0 = 99.9 | 86.3 / 93.7 = 89.8 | 85.8 / 99.4 = 92.1 |
| TypeScript | typestack/class-transformer | 100.0 / 100.0 = 100.0 | 100.0 / 100.0 = 100.0 | 92.1 / 100.0 = 95.9 |
| TypeScript | typestack/routing-controllers | 100.0 / 100.0 = 100.0 | 58.0 / 90.7 = 70.7 | 68.5 / 93.4 = 79.0 |

</details>

Two things about the count changed after this first look, for all tools alike. Where a library is missing, the Java and the C# compiler only
guess among several methods of a name, and a language server can lead from `to_string()` to `fmt`, or call a decorator above a method a call of
that method: such places are no longer judged. With the count as it stood on the day, the means were, for Codaris, codegraph and Repowise:
C 76.1, 83.2, 72.6; C# 94.6, 71.8, 97.5; C++ 86.3, 88.0, 92.6; Go 98.2, 97.3, 89.4; Java 99.1, 86.1, 99.7; JavaScript 86.2, 93.2, 85.2;
Kotlin 82.6, 65.6, 70.8; PHP 99.2, 86.6, 98.5; Python 99.1, 92.3, 93.3; Ruby 87.4, 68.5, 51.7; Rust 92.0, 85.0, 91.0; TypeScript 96.7, 82.4,
69.1.

A second change came between the second and the third set, for all tools alike, and was not carried back into the tables of the first two: an accessor
of C#, `set { … }`, goes by the name of its property, by which every tool reports it; the Kotlin referee reports calls of an object's own
`invoke`; and a class within a function of Kotlin is no longer taken for a part of that function.

## Count it again

[`first-first-look.json.xz`](first-first-look.json.xz), [`second-first-look.json.xz`](second-first-look.json.xz) and
[`third-first-look.json.xz`](third-first-look.json.xz) hold every call that the
referees bound and every link that each of the three tools gave, with the revision of each project.

```console
python -m pip install tree-sitter==0.25.2 tree-sitter-java==0.23.5 tree-sitter-typescript==0.23.2 tree-sitter-cpp==0.23.4 # and the other grammars that outline.py names
python validation/harness/referees/raw.py count validation/results/20270101-calls/second-first-look.json.xz /tmp/calls
```

It fetches the projects at their revisions and prints F1 for each tool. To get only the data, use `unpack`.
