class Nola < Formula
  desc "Local-first personal AI assistant CLI, TUI, and Web host"
  homepage "https://github.com/stuartofmine/Nola"
  version "0.1.1"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.1/Nola-cli-macos-aarch64-0.1.1.tar.gz"
      sha256 "17f772dac325e9c6035b76594acea8fcdb578c32097ed5026cbfde6aa0f784d3"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.1/Nola-cli-linux-aarch64-0.1.1.tar.gz"
      sha256 "39edf6a102b0b71cce4871dd618804f2655a07e90749e093c97f7e30435c1163"
    end
    on_intel do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.1/Nola-cli-linux-x86_64-0.1.1.tar.gz"
      sha256 "9ee17fc331368671af4d3aa211f2ce2c44c1c3cf9804a62a990594c324518da1"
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
