; A deffunction cannot take the name of an imported defgeneric.
(defmodule A (export ?ALL))
(defgeneric A::f)
(defmodule B (import A ?ALL))
(deffunction B::f () b)
