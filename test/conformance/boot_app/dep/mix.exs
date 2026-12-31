defmodule BootDep.MixProject do
  use Mix.Project

  def project do
    [app: :boot_dep, version: "0.1.0", elixirc_options: [debug_info: true]]
  end

  # Only the `.app` file names the modules.
  def application do
    [mod: {BootDep, []}, extra_applications: [:eex], env: [greeting: "default"]]
  end
end
