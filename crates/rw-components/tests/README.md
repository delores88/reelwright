# rw-components tests

`cargo test --manifest-path crates/rw-components/Cargo.toml` runs the unit tests in `src/tests.rs`
and the host contract in `host_contract.rs`.

## The HTTPS test origin needs Python with `cryptography`

Five of the unit tests download from a local HTTPS origin, `https_origin.py`, which makes a
throwaway certificate authority with the Python `cryptography` package. The tests start it as
`python -I -u https_origin.py <folder>`. Isolated mode (`-I`) leaves out the user site-packages and
every `PYTHON*` variable, so `cryptography` must be installed in that Python's own site-packages:

```
python -I -c "import cryptography"
```

must succeed for the python the tests use. A package installed with `pip install --user` does not
count.

Which python: `RW_TEST_PYTHON` when it is set, else the first `python` on `PATH`. To use another,
for example one whose site-packages has `cryptography`:

```
$env:RW_TEST_PYTHON = "C:\path\to\python.exe"
cargo test --manifest-path crates/rw-components/Cargo.toml
```

When the python can't import it, each of those tests fails with a message naming the python
(`sys.executable` and its version, and whether it came from `RW_TEST_PYTHON` or `PATH`) and this
fix, not with a parse error. `a_python_that_cannot_import_cryptography_is_named_with_the_fix`
checks that message with the test python run under `-S`, which hides every site-packages.
