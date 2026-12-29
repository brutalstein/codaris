# Homebrew formula template for Codaris (macOS arm64/x64 and Linux arm64/x64).
# Update `version` and `sha256` from SHA256SUMS.txt on each GitHub Release.
class Codaris < Formula
  desc "Local-first, hash-verified code navigation and MCP server for AI coding agents"
  homepage "https://github.com/brutalstein/codaris"
  version "0.5.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/brutalstein/codaris/releases/download/v#{version}/codaris-macos-arm64.tar.gz"
      sha256 "REPLACE_WITH_MACOS_ARM64_SHA256"
    end
    on_intel do
      url "https://github.com/brutalstein/codaris/releases/download/v#{version}/codaris-macos-x64.tar.gz"
      sha256 "REPLACE_WITH_MACOS_X64_SHA256"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/brutalstein/codaris/releases/download/v#{version}/codaris-linux-arm64.tar.gz"
      sha256 "REPLACE_WITH_LINUX_ARM64_SHA256"
    end
    on_intel do
      url "https://github.com/brutalstein/codaris/releases/download/v#{version}/codaris-linux-x64.tar.gz"
      sha256 "REPLACE_WITH_LINUX_X64_SHA256"
    end
  end

  def install
    bin.install "codaris"
    (share/"codaris").install "plugin" if File.directory?("plugin")
    generate_completions_from_executable(bin/"codaris", "completions")
  end

  test do
    assert_match "codaris #{version}", shell_output("#{bin}/codaris --version")
    assert_match "\"version\": \"#{version}\"", shell_output("#{bin}/codaris doctor --json")
  end
end
