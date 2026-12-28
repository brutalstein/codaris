# Homebrew formula template for Findex (macOS arm64/x64 and Linux arm64/x64).
# Update `version` and `sha256` from SHA256SUMS.txt on each GitHub Release.
class Findex < Formula
  desc "Local-first, hash-verified code navigation and MCP server for AI coding agents"
  homepage "https://github.com/brutalstein/findex"
  version "0.3.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/brutalstein/findex/releases/download/v#{version}/findex-macos-arm64.tar.gz"
      sha256 "REPLACE_WITH_MACOS_ARM64_SHA256"
    end
    on_intel do
      url "https://github.com/brutalstein/findex/releases/download/v#{version}/findex-macos-x64.tar.gz"
      sha256 "REPLACE_WITH_MACOS_X64_SHA256"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/brutalstein/findex/releases/download/v#{version}/findex-linux-arm64.tar.gz"
      sha256 "REPLACE_WITH_LINUX_ARM64_SHA256"
    end
    on_intel do
      url "https://github.com/brutalstein/findex/releases/download/v#{version}/findex-linux-x64.tar.gz"
      sha256 "REPLACE_WITH_LINUX_X64_SHA256"
    end
  end

  def install
    bin.install "findex"
    (share/"findex").install "plugin" if File.directory?("plugin")
    generate_completions_from_executable(bin/"findex", "completions")
  end

  test do
    assert_match "findex #{version}", shell_output("#{bin}/findex --version")
    assert_match "\"version\": \"#{version}\"", shell_output("#{bin}/findex doctor --json")
  end
end
