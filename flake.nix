{
  description = "Rust development environment for Prism";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { nixpkgs, ... }:
    let
      systems = [
        "aarch64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];

      forEachSystem = nixpkgs.lib.genAttrs systems;
    in
    {
      devShells = forEachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          inherit (pkgs) lib;

          platformPackages = lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ pkgs.libiconv ];
        in
        {
          default = pkgs.mkShell {
            packages =
              (with pkgs; [
                # Rust toolchain.
                rustc
                cargo
                clippy
                rustfmt
                rust-analyzer

                # Native build dependencies for aws-lc-sys (rustls).
                cmake
                pkg-config

                # External media tools used for probing, extraction, and remuxing.
                ffmpeg-headless
                yt-dlp

                # TLS roots for cargo and the CLI.
                cacert

                # Repository formatter.
                nixfmt-rs
              ])
              ++ platformPackages;

            RUST_BACKTRACE = "1";
            RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
            SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
          };
        }
      );

      formatter = forEachSystem (system: nixpkgs.legacyPackages.${system}.nixfmt-rs);
    };
}
