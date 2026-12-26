; C sees the q of B, but not the p that B itself only imports without exporting it.
(defmodule A (export deftemplate p q))
(deffacts A::d (p a) (q a))
(defmodule B (import A deftemplate p) (export deftemplate q))
(deffacts B::d (p b) (q b))
(defmodule C (import B deftemplate q))
(deffacts C::d (p c) (q c))
(defrule C::pair (p ?x) (q ?y) => (printout t "C p " ?x " q " ?y crlf))
(defrule MAIN::go => (focus C))
