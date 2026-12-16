class Nola < Formula
  desc "Local-first personal AI assistant CLI, TUI, and Web host"
  homepage "https://github.com/stuartofmine/Nola"
  version "0.1.0"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.0/Nola-cli-macos-aarch64-0.1.0.tar.gz"
      sha256 "709a7ab26aca761d0fb9aaa007aa9dc3a8cb75e0caedcf078ae201c53ce68770"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.0/Nola-cli-linux-aarch64-0.1.0.tar.gz"
      sha256 "08e1d8aad038c18467b6511b239b431ab91fe5cff67fa6350b3c59fdf1b4cc5d"
    end
    on_intel do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.0/Nola-cli-linux-x86_64-0.1.0.tar.gz"
      sha256 "ff72c1a5a3cf621b144c666272a11601a7d316394714c5471f4ae37422c7c17b"
    end
  end

  def install
    libexec.install "nola"
    libexec.install "web" if File.directory?("web")
    pkgshare.install "LICENSE" if File.exist?("LICENSE")
    (bin/"nola").write_env_script libexec/"nola", NOLA_WEB_ROOT: libexec/"web"
  end

  test do
    output = shell_output("#{bin}/nola version --json")
    assert_match version.to_s, output
  end
end
