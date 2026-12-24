; None of these assert the same fact, or CLIPS does not see that they do.
(deftemplate t (slot v) (slot w (default 5)) (multislot m) (multislot l (default a b)))
(deffunction pick (?x)
  (switch ?x
    (case (assert (t (v 1))) then first)
    (case (assert (t (v 2))) then second)
    (case (assert (t (v 1) (w 5.0))) then float)
    (case (assert (t (v 1) (m))) then empty)
    (case (assert (t (v 1) (l (create$ a b)))) then call)
    (case (assert (t (m 1 2))) then one-slot)
    (case (assert (t (m 1) (l 2))) then two-slots)
    (default none)))
(defrule r
  =>
  (printout t (pick x))
  (do-for-all-facts ((?f t)) TRUE
    (printout t " (" ?f:v " " ?f:w " " ?f:m " " ?f:l ")"))
  (printout t crlf))
