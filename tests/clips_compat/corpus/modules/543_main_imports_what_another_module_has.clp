; An import from MAIN also reaches what MAIN imports before it.
(defmodule A (export ?ALL))
(deftemplate A::item (slot v))
(deffunction A::twice (?x) (* 2 ?x))
(deffacts A::start (item (v 4)))
(defmodule MAIN
  (import A ?ALL)
  (export deftemplate item)
  (import MAIN deftemplate item)
  (export deffunction ?ALL)
  (import MAIN deffunction twice))
(defrule MAIN::use (item (v ?v)) => (printout t (twice ?v) crlf))
