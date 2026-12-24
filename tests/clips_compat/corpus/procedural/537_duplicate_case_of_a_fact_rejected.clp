; Both cases assert the same fact: the slots are in the order of the deftemplate
; and have their defaults when CLIPS compares them.
(deftemplate t (slot v) (slot w (default 5)))
(defrule r => (switch 1 (case (assert (t (v 1))) then a) (case (assert (t (w 5) (v 1))) then b)))
