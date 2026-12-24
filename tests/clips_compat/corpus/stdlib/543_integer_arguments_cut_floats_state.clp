; The functions that change or list something.
(deffunction v (?x) ?x)
(defmethod m 1 ((?x INTEGER)) (create$ first ?x))
(defmethod m 2 ((?x NUMBER)) (create$ second ?x))
(deffacts start (a) (b) (c))
(defrule exercise
  =>
  (printout t (setgen (v 41.9)) " " (gensym) crlf)
  (seed (v 7.9))
  (bind ?first (random))
  (seed 7)
  (printout t (eq ?first (random)) " " (random (v 5.0) (v 5.9)) crlf)
  (printout t (call-specific-method m (v 1.0) 5) (call-specific-method m (v 2.9) 5) crlf)
  (facts 0 (v 2.9) (v 1.5))
  (run (v 1.5)))
