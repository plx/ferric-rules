; Only MAIN exists while its lists are read.
(defmodule A (export ?ALL) (import A ?ALL))
