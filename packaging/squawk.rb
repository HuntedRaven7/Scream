cask "squawk" do
  version "0.1.0"
  sha256 "REPLACE_WITH_RELEASE_SHA256"

  url "https://github.com/HuntedRaven7/Scream/releases/download/v#{version}/Squawk-#{version}-aarch64.dmg"
  name "Squawk"
  desc "Local-first private voice dictation"
  homepage "https://github.com/HuntedRaven7/Scream"

  # Unsigned and not notarized for v1 (#40): Gatekeeper will warn on first open.
  caveats do
    <<~EOS
      Squawk macOS builds are unsigned for v1. If Gatekeeper blocks launch,
      verify the release SHA-256 and right-click the app -> Open.
    EOS
  end

  app "Squawk.app"
end
