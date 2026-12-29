defmodule Conf.SystemInfo do
  @moduledoc """
  Conformance program for `:erlang.system_info/1` and
  `:erlang.statistics/1`. The values that depend on the machine or on the
  runtime print only their shape.
  """

  def go do
    constants()
    shapes()
    statistics()
    memory()
    errors()
  end

  defp constants do
    for item <- [
          :otp_release,
          :driver_version,
          :nif_version,
          :machine,
          :compat_rel,
          :wordsize,
          {:wordsize, :internal},
          {:wordsize, :external},
          :endian,
          :emu_type,
          :build_type,
          :debug_compiled,
          :os_type,
          :os_version,
          :cpu_topology,
          {:cpu_topology, :defined},
          :dirty_io_schedulers,
          :thread_pool_size,
          :scheduler_bind_type,
          :threads,
          :smp_support,
          :atom_limit,
          :process_limit,
          :ets_limit,
          :port_parallelism,
          :heap_type,
          :min_heap_size,
          :min_bin_vheap_size,
          :fullsweep_after,
          :max_heap_size,
          :garbage_collection,
          :message_queue_data,
          :time_correction,
          :creation,
          :dist_ctrl,
          :dynamic_trace,
          :multi_scheduling_blockers,
          :sequential_tracer
        ] do
      IO.inspect({item, :erlang.system_info(item)})
    end
  end

  defp shapes do
    for item <- [
          :schedulers,
          :schedulers_online,
          :scheduler_id,
          :dirty_cpu_schedulers,
          :dirty_cpu_schedulers_online,
          :logical_processors,
          :process_count,
          :port_count,
          :port_limit,
          :atom_count,
          :ets_count,
          :start_time,
          :end_time
        ] do
      IO.inspect({item, is_integer(:erlang.system_info(item))})
    end

    for item <- [:version, :system_architecture, :system_version] do
      IO.inspect({item, match?([_ | _], :erlang.system_info(item))})
    end

    n = :erlang.system_info(:schedulers)
    IO.inspect(tuple_size(:erlang.system_info(:scheduler_bindings)) == n)
    IO.inspect(:erlang.system_info(:start_time) <= :erlang.monotonic_time())
    IO.inspect(:erlang.system_info(:end_time) > :erlang.monotonic_time())

    tables = :erlang.system_info(:ets_count)
    t = :ets.new(:t, [])
    IO.inspect(:erlang.system_info(:ets_count) - tables)
    :ets.delete(t)
    IO.inspect(System.schedulers_online() == n)
    IO.inspect(System.otp_release())
  end

  defp statistics do
    for item <- [:wall_clock, :runtime, :reductions, :exact_reductions] do
      {total, _} = :erlang.statistics(item)
      work(200_000)
      {later, since} = :erlang.statistics(item)
      IO.inspect({item, later >= total and since == later - total})
    end

    Process.sleep(15)
    {_, ms} = :erlang.statistics(:wall_clock)
    IO.inspect(ms >= 15)
    {_, n} = :erlang.statistics(:reductions)
    work(100_000)
    {_, m} = :erlang.statistics(:reductions)
    IO.inspect(n > 0 and m > 0)

    {switches, 0} = :erlang.statistics(:context_switches)
    Process.sleep(1)
    {later, 0} = :erlang.statistics(:context_switches)
    IO.inspect(later > switches)

    {n, words, 0} = :erlang.statistics(:garbage_collection)
    churn(300, [])
    {later_n, later_words, 0} = :erlang.statistics(:garbage_collection)
    IO.inspect({later_n > n, later_words > words})

    {{:input, input}, {:output, output}} = :erlang.statistics(:io)
    port = Port.open({:spawn, "cat"}, [:binary])
    Port.command(port, "hello")
    receive(do: ({^port, {:data, "hello"}} -> Port.close(port)))
    {{:input, later_input}, {:output, later_output}} = :erlang.statistics(:io)
    IO.inspect({later_input - input >= 5, later_output - output >= 5})

    for item <- [
          :run_queue,
          :total_run_queue_lengths,
          :total_run_queue_lengths_all,
          :total_active_tasks,
          :total_active_tasks_all
        ] do
      IO.inspect({item, :erlang.statistics(item) >= 0})
    end

    n = :erlang.system_info(:schedulers)

    for {item, more} <- [run_queue_lengths: 1, run_queue_lengths_all: 2, active_tasks: 1, active_tasks_all: 2] do
      IO.inspect({item, length(:erlang.statistics(item)) == n + more})
    end

    IO.inspect(Enum.sum(:erlang.statistics(:active_tasks)) >= 1)
    IO.inspect(:erlang.statistics(:scheduler_wall_time))
  end

  defp memory do
    kinds = Keyword.keys(:erlang.memory())
    IO.inspect(kinds)

    for kind <- kinds do
      IO.inspect({kind, :erlang.memory(kind) >= 0, Keyword.keys(:erlang.memory([kind, :total, kind]))})
    end

    IO.inspect(:erlang.memory([]))

    for kind <- [:nosuch, "total", 1, [:nosuch], [:total, 1]] do
      IO.inspect({kind, badarg(fn -> :erlang.memory(kind) end)})
    end
  end

  defp errors do
    for item <- [:nosuch, "wordsize", 1, {:nosuch, 1}, {:wordsize, :nosuch}, []] do
      IO.inspect({item, badarg(fn -> :erlang.system_info(item) end)})
    end

    for item <- [:nosuch, "io", 1, {:io, 1}, []] do
      IO.inspect({item, badarg(fn -> :erlang.statistics(item) end)})
    end
  end

  defp work(n), do: Enum.reduce(1..n, 0, &(&1 + &2))

  defp churn(0, acc), do: acc
  defp churn(n, _), do: churn(n - 1, Enum.to_list(1..2000))

  defp badarg(fun) do
    fun.()
  rescue
    ArgumentError -> :badarg
  end
end
