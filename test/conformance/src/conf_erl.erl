%% The Erlang part of Conf.Erl.
-module(conf_erl).
-export([booleans/0]).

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

catcher(F) ->
    try F() catch Class:Reason -> {Class, Reason} end.

show(X) ->
    erlang:display(X).
