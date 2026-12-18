class Nola < Formula
  desc "Local-first personal AI assistant CLI, TUI, and Web host"
  homepage "https://github.com/stuartofmine/Nola"
  version "0.1.2"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.2/Nola-cli-macos-aarch64-0.1.2.tar.gz"
      sha256 "5206f0a45620113e90827eadc1e8fab15df43ca13c4855969b78cc623fd085d6"
    end
    on_intel do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.2/Nola-cli-macos-x86_64-0.1.2.tar.gz"
      sha256 "671198040a1d3c02205772179e58f745c7fdfe8e9e81b280b7a2670e884850d5"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.2/Nola-cli-linux-aarch64-0.1.2.tar.gz"
      sha256 "726dbae2c310e50b28e793ea73b5180089f2f644a26ccf8f53193d4e98edceb5"
    end
    on_intel do
      url "https://github.com/stuartofmine/Nola/releases/download/v0.1.2/Nola-cli-linux-x86_64-0.1.2.tar.gz"
      sha256 "0997bd733fd05af991843ec69e29a4a0cdbcbe8fbf284b0eb6396f8546ada5c8"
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
