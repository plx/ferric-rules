;; A query's predicate and body can read the slots of a selected fact after it
;; is retracted: by the predicate itself, for the later tuples of an outer
;; member, across a nested query, and after a reset in a delayed body.
;; Level: interaction
;; Covers: fact queries, retract, reset, nested queries
(deftemplate item (slot id))
(deftemplate mark (slot id))
(deffacts items (item (id 1)) (item (id 2)) (item (id 3)))
(defglobal ?*stage* = 0)
(deffunction zap (?f) (retract ?f) TRUE)
(deffunction count-items () (length$ (find-all-facts ((?f item)) TRUE)))
(deffunction selected-and-retracted ()
  (length$ (find-all-facts ((?f item)) (and (zap ?f) (> ?f:id 1)))))
(deffunction pairs ()
  (do-for-all-facts ((?a item) (?b item)) (< ?a:id ?b:id)
    (retract ?a)
    (do-for-fact ((?m mark)) TRUE (retract ?m) (printout t "mark " ?m:id " "))
    (printout t ?a:id "-" ?b:id " ")))
(defrule in-callables
  =>
  (printout t (selected-and-retracted) " of 3, left " (count-items) crlf)
  (assert (item (id 4)) (item (id 5)) (item (id 6)) (mark (id 7)) (mark (id 8)))
  (pairs)
  (printout t "left " (count-items) crlf)
  (assert (phase 2)))
(defrule in-actions
  (phase 2)
  =>
  (assert (item (id 10)) (item (id 11)) (item (id 12)))
  (do-for-all-facts ((?a item) (?b item)) (and (> ?a:id 9) (< ?a:id ?b:id))
    (retract ?a)
    (printout t ?a:id "-" ?b:id " "))
  (printout t "left " (count-items) crlf)
  (delayed-do-for-all-facts ((?f item)) TRUE
    (if (= ?*stage* 0) then (bind ?*stage* 1) (reset) (bind ?*stage* 1))
    (printout t ?f:id " "))
  (printout t "left " (count-items) crlf)
  (halt))
