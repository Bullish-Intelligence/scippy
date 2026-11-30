Code search and code-aware agents need an index that says where each name is defined and used. Scippy builds that index for Python projects as a standard SCIP file, without running a type checker. It is a Rust library and command-line tool. It is early software, and its README says exactly which parts are supported and which are not.

## Highlights

- Scippy writes standard SCIP output, and the official `scip` command checks it, so any SCIP tool can read the result.
- Scippy resolves Python names across files with the Stack Graphs engine, and it never calls a type checker.
- The accuracy oracle compares Scippy with scip-python on real code, and the README reports 99.4% agreement on shared positions for mypy and 99.96% for rich.
- Scippy indexes the roots of a project in parallel, and the output file does not change with the number of workers.

## Who it is for

Scippy suits developers who build code search, navigation, or agent tools on SCIP. It runs on Linux x86_64 only. The TypeScript pack is a test guard and is not supported, and the metalayer is experimental.
