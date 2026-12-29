import Config

config :boot_app, from_runtime: System.get_env("BOOT_MODE")
# The time stamps of the reports differ.
:logger.set_primary_config(:level, :none)
