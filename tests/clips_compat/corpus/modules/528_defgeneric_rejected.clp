; The same holds for a defgeneric.
(defmodule A (export ?ALL))
(defgeneric A::f)
(defmodule B (import A defgeneric ?ALL))
(defgeneric B::f)
