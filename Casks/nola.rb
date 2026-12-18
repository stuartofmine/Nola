cask "nola" do
  arch arm: "aarch64"

  version "0.1.1"
  sha256 "cdefb4afe0405807da4684b8db2315186480ad7db0a02a5dac6e251b79209964"

  url "https://github.com/stuartofmine/Nola/releases/download/v0.1.1/Nola-macos-aarch64-0.1.1.pkg"
  name "Nola"
  desc "Local-first personal AI assistant desktop app"
  homepage "https://github.com/stuartofmine/Nola"

  depends_on arch: :arm64

  pkg "Nola-macos-aarch64-0.1.1.pkg"

  uninstall quit:    "com.nola.desktop",
            pkgutil: "com.nola.*"

  zap trash: [
    "~/Library/Application Support/Nola",
    "~/Library/Caches/com.nola.desktop",
  ]
end
