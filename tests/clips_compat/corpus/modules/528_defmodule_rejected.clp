; A module cannot import one name from two others.
(defmodule A (export ?ALL))
(deffunction A::f () a)
(defmodule B (export ?ALL))
(deffunction B::f () b)
(defmodule C (import A deffunction f) (import B deffunction f))
