%% `erlc` splits these patterns after a variable that is the size of a later segment.
-module(conf_split).
-export([all/1]).
%% The inliner copies the labels of `name/1` and `code/1`.
-compile({inline, [name/1, code/1]}).

all(B) ->
    Funs = [fun a1/1, fun a2/1, fun a3/1, fun a4/1, fun a5/1, fun a6/1,
            fun a9/1, fun b1/1, fun b2/1, fun b3/1, fun b4/1, fun b5/1, fun b6/1, fun b7/1,
            fun c1/1, fun c2/1, fun c3/1, fun d1/1, fun d2/1],
    [try F(B) catch Class:_ -> Class end || F <- Funs].

a1(<<N:4,X:N,_/binary>>) -> {N,X}.
a2(<<N:4,X:N,M:4,Y:M,_/binary>>) -> {N,X,M,Y}.
a3(B) -> <<N:4,X:N,M:4,Y:M,_/binary>> = B, {N,X,M,Y}.
a4(B) -> a4_([B]).
a4_([<<N:4,X:N,M:4,Y:M,_/binary>>|_]) -> {N,X,M,Y}.
a5(B) -> a5_({x,B}).
a5_({x,<<N:4,X:N,M:4,Y:M,_/binary>>}) -> {N,X,M,Y}; a5_(_)->no.
a6(<<N:4,X:N,M:4,Y:M,_/binary>>) when X>100 -> {big,N,X,M,Y}; a6(<<N:4,X:N,_/binary>>) -> {N,X}; a6(<<_:3,X:5,_/binary>>) -> {t,X}.
a9(B) -> self() ! {m,B}, receive {m,<<N:4,X:N,M:4,Y:M,_/binary>>} -> {N,X,M,Y} after 0 -> receive {m,_} -> no end end.
b1(B) -> b1_(B,B).
b1_(<<N:4,X:N,_/binary>>,<<M:4,Y:M,_/binary>>) -> {N,X,M,Y}.
b2(B) -> b2_(B,B).
b2_(<<N:4,X:N,_/binary>>,<<M:4,Y:M,_/binary>>) -> {N,X,M,Y}; b2_(_,_)->no.
b3(B) -> F=fun(<<N:4,X:N,M:4,Y:M,_/binary>>) -> {N,X,M,Y} end, F(B).
b4(B) -> try <<N:4,X:N,M:4,Y:M,_/binary>> = B, {N,X,M,Y} catch error:_ -> bad end.
b5(B) -> b5_([B]).
b5_([<<N:4,X:N,_/binary>>|_]) -> {N,X}.
b6(B) -> case {B,1} of {<<N:4,X:N,K:4,Y:K,_/binary>>,1} -> {N,X,K,Y}; _ -> no end.
b7(B) -> case #{k=>B} of #{k:=<<N:4,X:N,M:4,Y:M,_/binary>>} -> {N,X,M,Y} end.

c1(<<N, X:N, M, Y:M, K, Z:K, _:7, Rest/binary>>) -> {X, Y, Z, Rest};
c1(<<N, X:N, M, Y:M, K, Z:K, Rest/binary>>) -> {short, X, Y, Z, Rest};
c1(_) -> no.
c2(<<N:4, X:N, M:4, Y:M, K:4, Z:K, J:4, W:J, Rest/binary>>) -> {X, Y, Z, W, Rest};
c2(<<1, Rest/binary>>) -> {one, Rest};
c2(<<N:4, X:N, M:4, Y:M, 5, _/binary>>) when X =:= Y -> five;
c2(_) -> no.
c3(B) -> [case B of
              <<N:4, X:N, M:4, Y:M, L, _/binary>> when L =:= Last -> {X, Y, L};
              <<N:4, X:N, _/binary>> when X > 100 -> {big, X};
              _ -> no
          end || Last <- [1, 7, 8]].

d1(<<N, Key:N/binary, M, Val:M/binary, Rest/binary>>) -> {Key, Val, name(Rest)};
d1(<<N, Key:N/binary, Rest/binary>>) -> {Key, name(Rest)};
d1(_) -> bad.
d2(<<N:4, X:N, M:4, Y:M, Rest/binary>>) -> {X, Y, code(Rest), name(Rest)};
d2(<<_, Rest/binary>>) -> code(Rest);
d2(_) -> bad.

name(<<N, Name:N/binary, M, Alias:M/binary>>) -> {Name, Alias};
name(<<N, Name:N/binary>>) -> Name;
name(_) -> none.

code(<<N:4, X:N, M:4, Y:M, _/binary>>) when X > Y -> {X, Y};
code(<<N:4, X:N, _/binary>>) -> X;
code(_) -> none.
