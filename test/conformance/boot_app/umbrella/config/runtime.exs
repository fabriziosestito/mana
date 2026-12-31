import Config

config :boot_app, from_runtime: System.get_env("BOOT_MODE")
# On BEAM, the logger runs at this point with the default level.
:logger.set_primary_config(:level, :none)

config :boot_app, same: [y: 2]
config :boot_app, BootApp.Settings, deep: [b: [c: 4]], list: [3], text: "é"
config :boot_settings, deep: [a: [c: 2]], runtime: {config_env(), config_target()}

config :boot_settings,
  read: {read_config(:boot_app)[:same], read_config(:boot_settings)[:env], read_config(:none)}

for key <- [:k1, :k2], do: config(:boot_ghost, key, String.upcase("#{key}"))

if System.get_env("BOOT_MODE") == "import", do: import_config("imported.exs")
if System.get_env("BOOT_MODE") == "config_raises", do: raise("in runtime.exs")
