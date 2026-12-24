; The same holds for a defglobal. The global before it is defined.
(defmodule A (export ?ALL))
(defglobal A ?*g* = a)
(defmodule B (import A ?ALL))
(defglobal B ?*mine* = 1 ?*g* = b)
