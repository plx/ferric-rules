; The salience of a rule can leave another module current. The rule and the relations that it
; names then belong to that module.
(defmodule A)
(defrule A::set (declare (salience (progn (set-current-module MAIN) 1))) (p ?x)
  => (printout t "set " ?x " " (get-current-module) crlf))
(defmodule B)
(defrule B::focus (declare (salience (progn (focus A) 2))) (q ?x)
  => (printout t "focus " ?x " " (get-current-module) crlf))
