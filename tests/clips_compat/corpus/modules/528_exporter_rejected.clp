; The exporting module cannot add a name that an importing one already has.
(defmodule A (export ?ALL))
(defmodule B (import A ?ALL))
(deffunction B::f () b)
(deffunction A::f () a)
