; get-current-module and set-current-module in rules, functions and commands.
(defmodule A)
(defmodule B)
(deffunction B::in-b ()
  (create$ (get-current-module) (set-current-module A) (get-current-module)))
(defrule MAIN::r =>
  (printout t (get-current-module) (set-current-module A) (get-current-module) crlf)
  (printout t (set-current-module NOPE) (get-current-module) crlf)
  (build "(defrule built =>)")
  (printout t (get-defrule-list *) crlf))
(defrule MAIN::s (declare (salience -1)) => (printout t (get-current-module) crlf))
(defrule B::t => (printout t (in-b) (get-current-module) crlf))
