; Only the last name of the list has to be exported. The import of hidden has no
; effect: C gets a relation of its own.
(defmodule A (export deftemplate shown))
(deftemplate A::shown (slot v))
(deftemplate A::hidden (slot v))
(deffacts A::start (shown (v 1)))
(defmodule C (import A deftemplate hidden shown))
(deffacts C::start (hidden 2 3))
(defrule C::use
  (shown (v ?v))
  (hidden $?all)
  =>
  (printout t ?v " " ?all crlf))
(defrule MAIN::first => (focus C))
