%% The Erlang part of Conf.Erl.
-module(conf_erl).
-export([booleans/0, map_generators/0]).

%% 'not', 'and', 'or', and 'xor' take only booleans. In a guard, another operand
%% makes the clause fail.
booleans() ->
    Terms = [true, false, nil, 1, []],
    lists:foreach(fun(X) ->
        show({X, 'not', catcher(fun() -> not X end), guard_not(X)}),
        lists:foreach(fun(Y) ->
            show({X, Y,
                  catcher(fun() -> X and Y end), guard_and(X, Y),
                  catcher(fun() -> X or Y end), guard_or(X, Y),
                  catcher(fun() -> X xor Y end), guard_xor(X, Y),
                  guard_mixed(X, Y)})
        end, Terms)
    end, Terms),
    show(catcher(fun() -> (hd(Terms) =:= true) and not is_atom(1) end)),
    show(catcher(fun() -> apply(erlang, 'not', [nil]) end)).

guard_not(X) when not X -> yes;
guard_not(_) -> no.

guard_and(X, Y) when X and Y -> yes;
guard_and(_, _) -> no.

guard_or(X, Y) when X or Y -> yes;
guard_or(_, _) -> no.

guard_xor(X, Y) when X xor Y -> yes;
guard_xor(_, _) -> no.

guard_mixed(X, Y) when not (is_integer(X) and (X > Y)), is_atom(X) or Y; X -> yes;
guard_mixed(_, _) -> no.

%% A map generator iterates with functions of erts_internal.
map_generators() ->
    Small = #{1 => 1, 2 => 2, 3 => 3},
    Big = maps:from_list([{N, N * N} || N <- lists:seq(1, 100)]),
    show(#{K => V * 2 || K := V <- Small}),
    show([{K, V} || K := V <- Small, V > 1]),
    show(<< <<V>> || _ := V <- Small >>),
    show(lists:sum([V || _ := V <- Big])),
    show(map_size(#{V => K || K := V <- Big, V rem 2 =:= 0})),
    show([K || K := _ <- #{}]),
    show(lists:sort([K || K := _ <- maps:iterator(Small)])),
    show([K || K := _ <- maps:iterator(Small, reversed)]),
    {_, _, Rest} = maps:next(maps:iterator(#{x => 1})),
    show([K || K := _ <- Rest]),
    show([catcher(fun() -> [K || K := _ <- X] end) || X <- [[], none, 1, [0 | b], {a, b, c}]]).

catcher(F) ->
    try F() catch Class:Reason -> {Class, Reason} end.

show(X) ->
    erlang:display(X).
