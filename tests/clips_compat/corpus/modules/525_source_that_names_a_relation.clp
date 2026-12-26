; A command takes the deffacts of A away. Then nothing but the source of a construct of B
; uses each `u` relation of A, which B imports, and that keeps it in use. C has relations of
; its own of these names, so the `v` relations of A are free. So is the `initial-fact` of A,
; which is not that of MAIN.
(defmodule A (export deftemplate u1 u2 u3 u4 u5 u6 u7 u8 u9))
(deffacts A::names
  (u1) (u2) (u3) (u4) (u5) (u6) (u7) (u8) (u9) (v1) (v2) (v3) (initial-fact))
(deffunction A::replace ($?names)
  (progn$ (?name ?names)
    (printout t ?name crlf)
    (printout t (build (str-cat "(deftemplate " ?name " (slot x))")) crlf)))
(defmodule B (import A deftemplate ?ALL))
(deffunction B::f (?x) (if ?x then (assert (u1 ?x))))
(deffunction B::q () (any-factp ((?f u2)) TRUE))
(defmethod B::m ((?x INTEGER (any-factp ((?f u3)) TRUE))) 1)
(defglobal B ?*g* = (any-factp ((?f u4)) TRUE))
(deftemplate B::t (slot x (default-dynamic (any-factp ((?f u5)) TRUE))))
(defrule B::r (never) (test (any-factp ((?f u6)) TRUE)) => (progn (assert (u7))))
(defrule B::s (declare (salience (length$ (find-fact ((?f u8)) TRUE)))) (never) =>)
(deffacts B::d (some (length$ (find-fact ((?f u9)) TRUE))))
(defmodule C)
(deffunction C::f (?x) (if ?x then (assert (u1 ?x) (v1 ?x))))
(deftemplate C::t (slot x (default-dynamic (any-factp ((?f v1)) TRUE))))
(defrule C::r (v2) (test (any-factp ((?f v2)) TRUE)) => (assert (v3) (initial-fact)))
(deffacts C::d (v2) (initial-fact 1))
