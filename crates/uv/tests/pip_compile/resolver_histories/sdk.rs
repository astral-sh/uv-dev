//! Boto3's 1.33–1.35 series and Botocore's 1.32–1.35 series on PyPI.
//!
//! No patch numbers are missing. For each Boto3 wheel, its Botocore requirement
//! starts at the corresponding patch and ends at the next minor. The extra
//! Botocore series lets a request below all of those bounds succeed on its own.
//!
//! Version lists come from PyPI release JSON. Bounds come from the Boto3 wheels' `Requires-Dist: botocore`.
//! Other dependencies are omitted from this fixture.

use std::fmt::Write;

use anyhow::Result;
use assert_fs::prelude::*;

use uv_test::packse::PackseServer;
use uv_test::uv_snapshot;

fn server() -> Result<PackseServer> {
    let mut index = String::new();
    for patch in 0..=7 {
        writeln!(index, r#"[packages.botocore.versions."1.32.{patch}"]"#)?;
    }
    for (minor, last_patch) in [(33, 13), (34, 162), (35, 99)] {
        let next = minor + 1;
        for patch in 0..=last_patch {
            let version = format!("1.{minor}.{patch}");
            writeln!(index, r#"[packages.botocore.versions."{version}"]"#)?;
            writeln!(index, r#"[packages.boto3.versions."{version}"]"#)?;
            writeln!(index, r#"requires = ["botocore>={version},<1.{next}.0"]"#)?;
        }
    }
    Ok(PackseServer::from_inline_toml(&index)?)
}

/// Each patch sets a different minimum. All 163 minima are above the requested range.
#[test]
fn sdk_patch_releases_raise_the_same_lower_bound() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = server()?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("boto3>=1.34,<1.35\nbotocore<1.33\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 1 (failure)
    ----- stderr -----
    error: No solution found when resolving dependencies
      cause: Because boto3==1.34.0 depends on botocore>=1.34.0,<1.35.0 and boto3==1.34.1 depends on botocore>=1.34.1,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.1 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.2 depends on botocore>=1.34.2,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.2 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.3 depends on botocore>=1.34.3,<1.35.0 and boto3==1.34.4 depends on botocore>=1.34.4,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.4 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.5 depends on botocore>=1.34.5,<1.35.0 and boto3==1.34.6 depends on botocore>=1.34.6,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.6 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.7 depends on botocore>=1.34.7,<1.35.0 and boto3==1.34.8 depends on botocore>=1.34.8,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.8 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.9 depends on botocore>=1.34.9,<1.35.0 and boto3==1.34.10 depends on botocore>=1.34.10,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.10 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.11 depends on botocore>=1.34.11,<1.35.0 and boto3==1.34.12 depends on botocore>=1.34.12,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.12 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.13 depends on botocore>=1.34.13,<1.35.0 and boto3==1.34.14 depends on botocore>=1.34.14,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.14 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.15 depends on botocore>=1.34.15,<1.35.0 and boto3==1.34.16 depends on botocore>=1.34.16,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.16 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.17 depends on botocore>=1.34.17,<1.35.0 and boto3==1.34.18 depends on botocore>=1.34.18,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.18 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.19 depends on botocore>=1.34.19,<1.35.0 and boto3==1.34.20 depends on botocore>=1.34.20,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.20 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.21 depends on botocore>=1.34.21,<1.35.0 and boto3==1.34.22 depends on botocore>=1.34.22,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.22 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.23 depends on botocore>=1.34.23,<1.35.0 and boto3==1.34.24 depends on botocore>=1.34.24,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.24 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.25 depends on botocore>=1.34.25,<1.35.0 and boto3==1.34.26 depends on botocore>=1.34.26,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.26 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.27 depends on botocore>=1.34.27,<1.35.0 and boto3==1.34.28 depends on botocore>=1.34.28,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.28 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.29 depends on botocore>=1.34.29,<1.35.0 and boto3==1.34.30 depends on botocore>=1.34.30,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.30 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.31 depends on botocore>=1.34.31,<1.35.0 and boto3==1.34.32 depends on botocore>=1.34.32,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.32 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.33 depends on botocore>=1.34.33,<1.35.0 and boto3==1.34.34 depends on botocore>=1.34.34,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.34 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.35 depends on botocore>=1.34.35,<1.35.0 and boto3==1.34.36 depends on botocore>=1.34.36,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.36 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.37 depends on botocore>=1.34.37,<1.35.0 and boto3==1.34.38 depends on botocore>=1.34.38,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.38 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.39 depends on botocore>=1.34.39,<1.35.0 and boto3==1.34.40 depends on botocore>=1.34.40,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.40 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.41 depends on botocore>=1.34.41,<1.35.0 and boto3==1.34.42 depends on botocore>=1.34.42,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.42 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.43 depends on botocore>=1.34.43,<1.35.0 and boto3==1.34.44 depends on botocore>=1.34.44,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.44 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.45 depends on botocore>=1.34.45,<1.35.0 and boto3==1.34.46 depends on botocore>=1.34.46,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.46 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.47 depends on botocore>=1.34.47,<1.35.0 and boto3==1.34.48 depends on botocore>=1.34.48,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.48 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.49 depends on botocore>=1.34.49,<1.35.0 and boto3==1.34.50 depends on botocore>=1.34.50,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.50 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.51 depends on botocore>=1.34.51,<1.35.0 and boto3==1.34.52 depends on botocore>=1.34.52,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.52 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.53 depends on botocore>=1.34.53,<1.35.0 and boto3==1.34.54 depends on botocore>=1.34.54,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.54 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.55 depends on botocore>=1.34.55,<1.35.0 and boto3==1.34.56 depends on botocore>=1.34.56,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.56 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.57 depends on botocore>=1.34.57,<1.35.0 and boto3==1.34.58 depends on botocore>=1.34.58,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.58 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.59 depends on botocore>=1.34.59,<1.35.0 and boto3==1.34.60 depends on botocore>=1.34.60,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.60 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.61 depends on botocore>=1.34.61,<1.35.0 and boto3==1.34.62 depends on botocore>=1.34.62,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.62 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.63 depends on botocore>=1.34.63,<1.35.0 and boto3==1.34.64 depends on botocore>=1.34.64,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.64 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.65 depends on botocore>=1.34.65,<1.35.0 and boto3==1.34.66 depends on botocore>=1.34.66,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.66 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.67 depends on botocore>=1.34.67,<1.35.0 and boto3==1.34.68 depends on botocore>=1.34.68,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.68 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.69 depends on botocore>=1.34.69,<1.35.0 and boto3==1.34.70 depends on botocore>=1.34.70,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.70 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.71 depends on botocore>=1.34.71,<1.35.0 and boto3==1.34.72 depends on botocore>=1.34.72,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.72 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.73 depends on botocore>=1.34.73,<1.35.0 and boto3==1.34.74 depends on botocore>=1.34.74,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.74 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.75 depends on botocore>=1.34.75,<1.35.0 and boto3==1.34.76 depends on botocore>=1.34.76,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.76 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.77 depends on botocore>=1.34.77,<1.35.0 and boto3==1.34.78 depends on botocore>=1.34.78,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.78 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.79 depends on botocore>=1.34.79,<1.35.0 and boto3==1.34.80 depends on botocore>=1.34.80,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.80 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.81 depends on botocore>=1.34.81,<1.35.0 and boto3==1.34.82 depends on botocore>=1.34.82,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.82 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.83 depends on botocore>=1.34.83,<1.35.0 and boto3==1.34.84 depends on botocore>=1.34.84,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.84 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.85 depends on botocore>=1.34.85,<1.35.0 and boto3==1.34.86 depends on botocore>=1.34.86,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.86 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.87 depends on botocore>=1.34.87,<1.35.0 and boto3==1.34.88 depends on botocore>=1.34.88,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.88 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.89 depends on botocore>=1.34.89,<1.35.0 and boto3==1.34.90 depends on botocore>=1.34.90,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.90 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.91 depends on botocore>=1.34.91,<1.35.0 and boto3==1.34.92 depends on botocore>=1.34.92,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.92 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.93 depends on botocore>=1.34.93,<1.35.0 and boto3==1.34.94 depends on botocore>=1.34.94,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.94 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.95 depends on botocore>=1.34.95,<1.35.0 and boto3==1.34.96 depends on botocore>=1.34.96,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.96 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.97 depends on botocore>=1.34.97,<1.35.0 and boto3==1.34.98 depends on botocore>=1.34.98,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.98 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.99 depends on botocore>=1.34.99,<1.35.0 and boto3==1.34.100 depends on botocore>=1.34.100,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.100 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.101 depends on botocore>=1.34.101,<1.35.0 and boto3==1.34.102 depends on botocore>=1.34.102,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.102 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.103 depends on botocore>=1.34.103,<1.35.0 and boto3==1.34.104 depends on botocore>=1.34.104,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.104 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.105 depends on botocore>=1.34.105,<1.35.0 and boto3==1.34.106 depends on botocore>=1.34.106,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.106 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.107 depends on botocore>=1.34.107,<1.35.0 and boto3==1.34.108 depends on botocore>=1.34.108,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.108 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.109 depends on botocore>=1.34.109,<1.35.0 and boto3==1.34.110 depends on botocore>=1.34.110,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.110 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.111 depends on botocore>=1.34.111,<1.35.0 and boto3==1.34.112 depends on botocore>=1.34.112,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.112 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.113 depends on botocore>=1.34.113,<1.35.0 and boto3==1.34.114 depends on botocore>=1.34.114,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.114 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.115 depends on botocore>=1.34.115,<1.35.0 and boto3==1.34.116 depends on botocore>=1.34.116,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.116 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.117 depends on botocore>=1.34.117,<1.35.0 and boto3==1.34.118 depends on botocore>=1.34.118,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.118 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.119 depends on botocore>=1.34.119,<1.35.0 and boto3==1.34.120 depends on botocore>=1.34.120,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.120 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.121 depends on botocore>=1.34.121,<1.35.0 and boto3==1.34.122 depends on botocore>=1.34.122,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.122 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.123 depends on botocore>=1.34.123,<1.35.0 and boto3==1.34.124 depends on botocore>=1.34.124,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.124 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.125 depends on botocore>=1.34.125,<1.35.0 and boto3==1.34.126 depends on botocore>=1.34.126,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.126 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.127 depends on botocore>=1.34.127,<1.35.0 and boto3==1.34.128 depends on botocore>=1.34.128,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.128 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.129 depends on botocore>=1.34.129,<1.35.0 and boto3==1.34.130 depends on botocore>=1.34.130,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.130 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.131 depends on botocore>=1.34.131,<1.35.0 and boto3==1.34.132 depends on botocore>=1.34.132,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.132 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.133 depends on botocore>=1.34.133,<1.35.0 and boto3==1.34.134 depends on botocore>=1.34.134,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.134 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.135 depends on botocore>=1.34.135,<1.35.0 and boto3==1.34.136 depends on botocore>=1.34.136,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.136 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.137 depends on botocore>=1.34.137,<1.35.0 and boto3==1.34.138 depends on botocore>=1.34.138,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.138 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.139 depends on botocore>=1.34.139,<1.35.0 and boto3==1.34.140 depends on botocore>=1.34.140,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.140 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.141 depends on botocore>=1.34.141,<1.35.0 and boto3==1.34.142 depends on botocore>=1.34.142,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.142 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.143 depends on botocore>=1.34.143,<1.35.0 and boto3==1.34.144 depends on botocore>=1.34.144,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.144 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.145 depends on botocore>=1.34.145,<1.35.0 and boto3==1.34.146 depends on botocore>=1.34.146,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.146 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.147 depends on botocore>=1.34.147,<1.35.0 and boto3==1.34.148 depends on botocore>=1.34.148,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.148 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.149 depends on botocore>=1.34.149,<1.35.0 and boto3==1.34.150 depends on botocore>=1.34.150,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.150 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.151 depends on botocore>=1.34.151,<1.35.0 and boto3==1.34.152 depends on botocore>=1.34.152,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.152 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.153 depends on botocore>=1.34.153,<1.35.0 and boto3==1.34.154 depends on botocore>=1.34.154,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.154 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.155 depends on botocore>=1.34.155,<1.35.0 and boto3==1.34.156 depends on botocore>=1.34.156,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.156 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.157 depends on botocore>=1.34.157,<1.35.0 and boto3==1.34.158 depends on botocore>=1.34.158,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.158 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.159 depends on botocore>=1.34.159,<1.35.0 and boto3==1.34.160 depends on botocore>=1.34.160,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.160 depends on botocore>=1.34.0,<1.35.0.
             And because boto3==1.34.161 depends on botocore>=1.34.161,<1.35.0 and boto3==1.34.162 depends on botocore>=1.34.162,<1.35.0, we can conclude that boto3>=1.34.0,<=1.34.162 depends on botocore>=1.34.0,<1.35.0.
             And because you require boto3>=1.34,<1.35 and botocore<1.33, we can conclude that your requirements are unsatisfiable.
    ");
    Ok(())
}

/// The newest SDK rejects this pin. The matching patch is in the middle of the series.
#[test]
fn sdk_can_backtrack_to_an_older_patch() -> Result<()> {
    let context = uv_test::test_context!("3.12");
    let server = server()?;
    context
        .temp_dir
        .child("requirements.in")
        .write_str("boto3>=1.34,<1.35\nbotocore==1.34.70\n")?;

    uv_snapshot!(context.filters(), context.pip_compile()
        .arg("requirements.in")
        .arg("--index-url").arg(server.index_url()), @"
    exit_code: 0 (success)
    ----- stdout -----
    # This file was autogenerated by uv via the following command:
    #    uv pip compile --cache-dir [CACHE_DIR] requirements.in
    boto3==1.34.70
        # via -r requirements.in
    botocore==1.34.70
        # via
        #   -r requirements.in
        #   boto3

    ----- stderr -----
    Resolved 2 packages in [TIME]
    ");
    Ok(())
}
