%% Functions that wait in a call and do not need a large term any more. The heap
%% limit ends a process that keeps the terms.
-module(conf_waits).
-export([go/0, id/1, len/1]).

go() ->
    lim(unused_param, fun() -> up(300, []) end),
    lim(receive_body, fun() -> rb(300) end),
    lim(receive_after, fun() -> ra(300) end),
    lim(dyn_call, fun() -> dc(300, ?MODULE) end),
    lim(apply3, fun() -> a3(300, ?MODULE) end),
    lim(apply2, fun() -> a2(300, fun ?MODULE:id/1) end),
    lim(fail_clause, fun() -> fc(300) end),
    lim(maybe_, fun() -> mb(300) end),
    lim(try_of, fun() -> tr(300) end),
    lim(try_after, fun() -> ta(300) end),
    lim(funcap, fun() -> fcp(300) end),
    lim(binmatch, fun() -> bm(300) end),
    lim(dyn_then, fun() -> dt(300, ?MODULE) end),
    lim(sel_receive_tail, fun() -> sr(300) end),
    lim(skipped_clause, fun() -> f2(300) end),
    lim(skipped_guard, fun() -> bl(300) end),
    {A, B} = pair(1),
    io:format("~p~n", [{A, B}]),
    io:format("~p~n", [try no_match(2) catch C:R -> {C, R} end]),
    io:format("~p~n", [dropped([1, 2, 3])]).

lim(Name, F) ->
    {P, R} = spawn_opt(fun() -> exit({done, erlang:phash2(F())}) end,
       [monitor, {max_heap_size, #{size => 300000, kill => true, error_logger => false}}]),
    receive {'DOWN', R, process, P, Why} -> io:format("~p ~p~n", [Name, Why]) end.

list(N) -> lists:seq(N, N + 2000).
len(L) -> length(L).
id(X) -> binary_to_term(term_to_binary(X)).

%% the parameter _Old has no read
up(0, _Old) -> [];
up(N, _Old) -> L = list(N), S = length(L), [S | up(N - 1, L)].

rb(0) -> [];
rb(N) ->
    Big = list(N),
    self() ! {go, N},
    receive {go, N} -> S = length(Big), [S | rb(N - 1)] end.

ra(0) -> [];
ra(N) ->
    Big = list(N),
    receive {never, N} -> x after 0 -> S = length(Big), [S | ra(N - 1)] end.

dc(0, _) -> [];
dc(N, M) -> L = list(N), S = length(L), [S | M:id(dc2(N - 1, M))].
dc2(N, M) -> dc(N, M).

dt(0, _) -> [];
dt(N, M) -> Big = list(N), S = M:len(Big), [S | dt(N - 1, M)].

a3(0, _) -> [];
a3(N, M) -> L = list(N), S = apply(M, id(len), [L]), [S | a3(N - 1, M)].
a2(0, _) -> [];
a2(N, F) -> L = list(N), S = length(apply(F, [L])), [S | a2(N - 1, F)].

fc(0) -> [];
fc(N) ->
    case {id(b), list(N)} of
        {a, L} when length(L) > 1 -> L;
        {b, L2} -> S = length(L2), [S | fc(N - 1)]
    end.

mb(0) -> [];
mb(N) ->
    L = list(N),
    maybe
        ok ?= id(ok),
        S = length(L),
        [S | mb(N - 1)]
    else
        E -> {E, L}
    end.

tr(0) -> [];
tr(N) ->
    L = list(N),
    try id(length(L)) of S -> [S | tr(N - 1)] catch _:_ -> L end.

ta(0) -> [];
ta(N) ->
    L = list(N),
    S = length(L),
    try [S | ta(N - 1)] after id(N) end.

fcp(0) -> [];
fcp(N) ->
    L = list(N),
    F = fun(X) -> [X | L] end,
    S = length(F(1)),
    [S | fcp(N - 1)].

bm(0) -> [];
bm(N) ->
    B = list_to_binary(lists:duplicate(4000, 1)),
    <<A, Rest/binary>> = B,
    S = byte_size(Rest) + A, L = list(S), Q = length(L),
    [Q | bm(N - 1)].

sr(0) -> [];
sr(N) ->
    Big = list(N),
    self() ! {go, N},
    S = receive {go, N} -> length(Big) end,
    [S | sr(N - 1)].

f2(0) -> [];
f2(N) -> case list(N) of [_ | T] when hd(T) =:= 0 -> T; [A | _] -> [A | f2(N - 1)] end.
bl(0) -> [];
bl(N) ->
    case list_to_tuple(list(N)) of
        T when element(1, T) =:= 0 -> T;
        T2 -> E = element(1, T2), [E | bl(N - 1)]
    end.

pair(X) ->
    F = fun(Y) -> {X, Y} end,
    F(id(2)).

%% erlc reduces the case to an error.
no_match(X) ->
    {A, B} = case id(X) of _ -> x end,
    {A, B}.

dropped(P) ->
    _ = << <<(list_to_binary([V]))/binary, V:8>> || V <- id(P) && _W <- id(P) >>,
    P.
