; MAIN has ordered relations `p` and `q` and then imports deftemplates of these names.
; What it has named before keeps its meaning, whichever came first.
(deffunction MAIN::add-q (?x) (assert (q ?x)))
(defmodule A (export ?ALL))
(deftemplate A::p (slot v))
(deftemplate A::q (slot v))
(deffacts A::d (p (v 1)) (q (v 1)))
(deffunction MAIN::add-p (?x) (assert (p ?x)))
(deffunction MAIN::count () (length$ (find-all-facts ((?f p q)) TRUE)))
(defrule MAIN::see (p ?x) (q ?y) => (printout t "MAIN sees " ?x " " ?y crlf))
(defmodule MAIN (import A ?ALL))
