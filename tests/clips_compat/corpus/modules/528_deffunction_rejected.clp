; A module cannot define a function that it imports.
(defmodule A (export ?ALL))
(deffunction A::f () a)
(defmodule B (import A deffunction f))
(deffunction f () b)
