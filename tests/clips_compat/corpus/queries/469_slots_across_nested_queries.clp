;; A query's body can read the slots of a selected fact that a nested query
;; retracted, after that query has selected later facts and ended.
;; Level: interaction
;; Covers: fact queries, retract, modify, nested queries, loops
(deftemplate item (slot id))
(deftemplate task (slot n))
(deffacts start (item (id 1)) (item (id 2)) (task (n 0)))
(deffunction nested ()
  (do-for-all-facts ((?a item)) (< ?a:id 10)
    (loop-for-count (?i 1 3) do
      (do-for-fact ((?b item)) TRUE
        (modify ?b (id (+ ?b:id 10)))
        (printout t ?a:id "-" ?b:id " ")))
    (printout t "then " ?a:id crlf)))
(defrule in-callables
  =>
  (nested)
  (assert (phase 2)))
(defrule in-actions
  (phase 2)
  =>
  (do-for-all-facts ((?t task)) TRUE
    (if (< ?t:n 4) then (assert (task (n (+ ?t:n 1)))))
    (retract ?t)
    (do-for-fact ((?b item)) TRUE (retract ?b) (printout t "item " ?b:id " "))
    (printout t "task " ?t:n crlf))
  (printout t (length$ (find-all-facts ((?t task item)) TRUE)) " left" crlf))
