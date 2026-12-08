set shell := ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"]

# Everything this repository can do. `just` on its own lists it.
default:
    @just --list

# The door this shell was missing: bump the patch in Cargo.toml (and the
# quire-gpui entry in Cargo.lock), build the release exe with --locked, commit
# and push the bump as its own `chore(release): <version>`, then put the
# build in C:\workshop\quire-gpui-<version>\quire-gpui-<version>.exe. The
# folder is new every release, so an older deploy is never overwritten and a
# running instance is never in the way. The bump precedes the build because
# build.rs stamps the exe's version resource from the same Cargo.toml key.
deploy-workshop:
    powershell -NoProfile -ExecutionPolicy Bypass -File install\deploy-workshop.ps1
