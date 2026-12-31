{
  lib,
  buildPythonPackage,
  pythonOlder,
  rustPlatform,
  pkg-config,
  libevdev,
  libxkbcommon,
  udev,
}:

buildPythonPackage {
  pname = "map2";
  # Python writes 3.0.0-rc1 as 3.0.0rc1
  version = lib.replaceStrings [ "-" ] [ "" ] (lib.importTOML ../Cargo.toml).package.version;
  pyproject = true;
  disabled = pythonOlder "3.10";

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.lock
      ../Cargo.toml
      ../LICENSE
      ../README.md
      ../build.rs
      ../evdev-rs
      ../pyproject.toml
      ../python
      ../src
    ];
  };

  cargoDeps = rustPlatform.importCargoLock { lockFile = ../Cargo.lock; };

  nativeBuildInputs = [
    pkg-config
    rustPlatform.cargoSetupHook
    rustPlatform.maturinBuildHook
  ];

  buildInputs = [
    libevdev
    libxkbcommon
    udev
  ];

  pythonImportsCheck = [
    "map2"
    "map2.testing"
  ];

  meta = {
    description = "Linux input remapping library";
    homepage = "https://github.com/shiro/map2";
    changelog = "https://github.com/shiro/map2/blob/master/CHANGELOG.md";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
}
