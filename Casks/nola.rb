cask "nola" do
  arch arm: "aarch64"

  version "0.1.0"
  sha256 "77c309de686bdfb2ec386c286e12511fd35d41b9643485be2b7afffb32eef87b"

  url "https://github.com/stuartofmine/Nola/releases/download/v0.1.0/Nola-macos-aarch64-0.1.0.pkg"
  name "Nola"
  desc "Local-first personal AI assistant desktop app"
  homepage "https://github.com/stuartofmine/Nola"

  depends_on arch: :arm64

  pkg "Nola-macos-aarch64-0.1.0.pkg"

  uninstall quit:    "com.nola.desktop",
            pkgutil: "com.nola.*"

  zap trash: [
    "~/Library/Application Support/Nola",
    "~/Library/Caches/com.nola.desktop",
  ]
end
