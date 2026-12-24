; In a fact of a template every list is a slot, whatever its name.
(deftemplate t
  (multislot modify) (multislot duplicate) (multislot assert) (slot bind) (slot if))
(deffunction f () 7)
(defrule assertion (declare (salience 2))
  => (assert (t (modify 0 (if TRUE then 1 else 2)) (duplicate (f) (progn 3))
                (assert (and TRUE FALSE) 4) (bind (f)) (if 5))))
(defrule modification (declare (salience 1))
  => (bind ?f (assert (t (modify 5))))
     (modify ?f (modify (if FALSE then 1 else 2) 6) (duplicate =(f)) (bind 8) (if (f))))
(defrule show => (facts))
