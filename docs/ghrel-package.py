import subprocess

pkg = "samuelstevens/usr-tmpfiles"

asset = {
    "darwin-arm64": "usr-tmpfiles-*-darwin-arm64.tar.gz",
    "darwin-x86_64": "usr-tmpfiles-*-darwin-x86_64.tar.gz",
    "linux-arm64": "usr-tmpfiles-*-linux-arm64.tar.gz",
    "linux-x86_64": "usr-tmpfiles-*-linux-x86_64.tar.gz",
}

binary = {
    "darwin-arm64": "usr-tmpfiles",
    "darwin-x86_64": "usr-tmpfiles",
    "linux-arm64": "usr-tmpfiles",
    "linux-x86_64": "usr-tmpfiles",
}


def ghrel_verify(*, version: str, bin_name: str):
    result = subprocess.run([bin_name, "--version"], capture_output=True, text=True)
    assert result.returncode == 0
    assert "usr-tmpfiles" in result.stdout
