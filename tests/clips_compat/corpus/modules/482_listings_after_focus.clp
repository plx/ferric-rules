; Listings and construct lists without a module argument show the module that
; `focus` made current, and `facts` its visible facts.
(defmodule MAIN (export deftemplate mt))
(deftemplate mt (slot x))
(deftemplate private (slot x))
(defglobal ?*mg* = 1)
(deffacts d (mt (x 1)) (private (x 2)))
(defrule start =>
  (focus A)
  (agenda)
  (rules)
  (facts)
  (printout t "start " (get-deftemplate-list) (get-defglobal-list) crlf))
(defrule last (declare (salience -10)) => (rules) (facts))
(defmodule A (import MAIN deftemplate mt))
(deftemplate at (slot x))
(defrule a1 => (rules) (agenda))
(defrule a2 (mt) => (printout t "a2 " (get-deftemplate-list) crlf))
