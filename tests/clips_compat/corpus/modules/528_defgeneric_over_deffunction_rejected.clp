; A defgeneric cannot take the name of an imported deffunction.
(defmodule A (export ?ALL))
(deffunction A::f () a)
(defmodule B (import A ?ALL))
(defgeneric B::f)
