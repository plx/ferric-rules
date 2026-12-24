; Relations, constructs that A imports itself, and system classes exist. A type
; with ?ALL or ?NONE names nothing that has to.
(defmodule MAIN (export ?ALL))
(defmodule BASE (export ?ALL))
(deftemplate BASE::item (slot v))
(defglobal BASE ?*limit* = 7)
(deffunction BASE::twice (?x) (* 2 ?x))
(defmethod BASE::kind ((?x INTEGER)) integer)
(defrule BASE::seed (go) => (assert (seeded)))
(defmodule A (import BASE ?ALL) (export ?ALL))
(defmodule C
  (import A deftemplate item go seeded)
  (import A defglobal limit)
  (import A deffunction twice)
  (import A defgeneric kind)
  (import A defclass INTEGER USER)
  (import MAIN deftemplate initial-fact))
(defmodule D (import MAIN deffunction ?ALL) (import A deftemplate ?NONE) (import A ?NONE))
(deffacts C::start (item (v 3)))
(defrule C::use
  (item (v ?v))
  =>
  (printout t (twice ?v) " " (kind ?v) " " ?*limit* crlf))
(defrule MAIN::first => (focus C D))
(defrule D::last => (printout t (get-current-module) crlf))
