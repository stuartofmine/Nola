cask "nola" do
  arch arm: "aarch64", intel: "x86_64"

  version "0.1.2"
  sha256 arm:   "780734688e98ed1c51d2b468e4458a0bf1d339f0e48973e1c3fa5b6a7a7b94af",
         intel: "8d9d22d24f87248c15af11be15a2ddf8ed931a52e7e8befda3583cd105e76ae1"

  url "https://github.com/stuartofmine/Nola/releases/download/v#{version}/Nola-macos-#{arch}-#{version}.pkg"
  name "Nola"
  desc "Local-first personal AI assistant desktop app"
  homepage "https://github.com/stuartofmine/Nola"

  pkg "Nola-macos-#{arch}-#{version}.pkg"

  uninstall quit:    "com.nola.desktop",
            pkgutil: "com.nola.*"

  zap trash: [
    "~/Library/Application Support/Nola",
    "~/Library/Caches/com.nola.desktop",
  ]
end
