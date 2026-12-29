defmodule Conf.Dates do
  @moduledoc """
  Conformance program for the calendar types. DateTime reads the time zone
  database from the environment of the :elixir application, and the Inspect
  implementations of the calendar types make calls with 9 and more arguments.
  """

  def go do
    d = ~U[2024-01-31 10:00:00.5Z]
    IO.inspect(d)
    IO.inspect([DateTime.to_naive(d), DateTime.to_date(d), DateTime.to_time(d)])
    IO.inspect(DateTime.add(d, 3600))
    IO.inspect(DateTime.add(d, -1, :day))
    IO.inspect(DateTime.new!(~D[2024-02-29], ~T[23:59:59]))
    IO.inspect(DateTime.from_naive!(~N[2024-02-29 00:00:00], "Etc/UTC"))
    IO.inspect(DateTime.shift(d, month: 1, hour: 20))
    IO.inspect(DateTime.shift_zone(d, "Etc/UTC"))
    IO.inspect(DateTime.shift_zone(d, "Europe/Rome"))
    IO.inspect(DateTime.now("Europe/Rome"))
    IO.inspect(DateTime.now!("Etc/UTC").time_zone)
    IO.inspect(DateTime.from_iso8601("2024-01-01T10:00:00+02:30"))
    IO.inspect(Calendar.strftime(d, "%A %d %B %Y %H:%M:%S.%f %z"))

    env =
      for key <- [:time_zone_database, :check_endianness, :ansi_syntax_colors, :none],
          do: Application.fetch_env(:elixir, key)

    IO.inspect(env)
    IO.inspect(Application.get_env(:kernel, :logger_level))
  end
end
