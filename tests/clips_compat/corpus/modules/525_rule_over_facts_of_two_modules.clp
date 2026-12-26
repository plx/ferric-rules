; A rule that is added later finds the facts of its relation alone.
(defmodule A)
(deffacts A::d (p a1) (p a2))
(defmodule B)
(deffacts B::d (p b))
(defmodule C (export ?ALL))
