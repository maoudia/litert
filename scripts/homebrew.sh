#!/usr/bin/env bash
# Writes the Homebrew formula and cask for one release.
# usage: scripts/homebrew.sh <tag> <dir holding the release files> <tap checkout>
set -euo pipefail
version=${1#v}
dist=$2
tap=$3
sha() { shasum -a 256 "$dist/$1" | cut -d' ' -f1; }
# Assigned first: a failure inside a heredoc substitution would not stop the script.
cli_mac=$(sha lmkit-aarch64-apple-darwin)
cli_linux=$(sha lmkit-x86_64-unknown-linux-gnu)
app_mac=$(sha lmkit-studio-aarch64-apple-darwin.tar.gz)
base=https://github.com/maoudia/litertlm-tools

mkdir -p "$tap/Formula" "$tap/Casks"

cat >"$tap/Formula/lmkit.rb" <<RUBY
class Lmkit < Formula
  desc "Command-line tool for LiteRT-LM models and server"
  homepage "$base"
  license "MIT"

  on_macos do
    depends_on arch: :arm64

    on_arm do
      url "$base/releases/download/v$version/lmkit-aarch64-apple-darwin"
      sha256 "$cli_mac"
    end
  end

  on_linux do
    depends_on arch: :x86_64

    on_intel do
      url "$base/releases/download/v$version/lmkit-x86_64-unknown-linux-gnu"
      sha256 "$cli_linux"
    end
  end

  def install
    bin.install Dir["lmkit-*"].first => "lmkit"
  end

  test do
    system bin/"lmkit", "--help"
  end
end
RUBY

cat >"$tap/Casks/lmkit-studio.rb" <<RUBY
cask "lmkit-studio" do
  version "$version"
  sha256 "$app_mac"

  url "$base/releases/download/v#{version}/lmkit-studio-aarch64-apple-darwin.tar.gz"
  name "LMKit Studio"
  desc "Desktop app for LiteRT-LM"
  homepage "$base"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "LMKit Studio.app"

  zap trash: "~/Library/Preferences/com.maoudia.lmkit.studio.plist"

  caveats <<~CAVEATS
    The app is not notarized. If macOS blocks it on first launch, allow it in
    System Settings > Privacy & Security.
  CAVEATS
end
RUBY
