; An implied deftemplate conflicts with one that an importing module defines.
(defmodule A (export ?ALL))
(defmodule B (import A ?ALL))
(deffacts A::d (p 1))
(deftemplate B::q (slot x))
(deffacts A::e (q 1))
